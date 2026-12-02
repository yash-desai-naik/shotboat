//! Win32 helpers: screen/window capture, monitors, window list, clipboard, OCR, files.

use anyhow::{Result, anyhow};
use image::RgbaImage;
use std::ffi::c_void;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::{CF_DIB, CF_UNICODETEXT};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn hwnd(v: isize) -> HWND {
    HWND(v as *mut c_void)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct R {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl R {
    pub fn from_rect(r: RECT) -> R {
        R { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top }
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    pub fn intersect(&self, o: &R) -> Option<R> {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = (self.x + self.w).min(o.x + o.w);
        let y1 = (self.y + self.h).min(o.y + o.h);
        (x1 > x0 && y1 > y0).then_some(R { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
    }
}

pub fn virtual_screen() -> R {
    unsafe {
        R {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            w: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            h: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    }
}

pub fn cursor_pos() -> (i32, i32) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

/// (monitor rect, work area) of the monitor containing a point.
pub fn monitor_at(x: i32, y: i32) -> (R, R) {
    unsafe {
        let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(m, &mut mi);
        (R::from_rect(mi.rcMonitor), R::from_rect(mi.rcWork))
    }
}

pub fn dpi_scale_at(x: i32, y: i32) -> f32 {
    use windows::Win32::UI::HiDpi::*;
    unsafe {
        let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let (mut dx, mut dy) = (96u32, 96u32);
        if GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() { dx as f32 / 96.0 } else { 1.0 }
    }
}

/// Wrap a 32bpp top-down DIB section for GDI drawing.
pub struct Dib {
    pub dc: HDC,
    pub bmp: HBITMAP,
    old: HGDIOBJ,
    pub bits: *mut u8,
    pub w: i32,
    pub h: i32,
}

impl Dib {
    pub fn new(w: i32, h: i32) -> Result<Dib> {
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            ReleaseDC(None, screen);
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let old = SelectObject(dc, bmp.into());
            Ok(Dib { dc, bmp, old, bits: bits as *mut u8, w, h })
        }
    }
    pub fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.bits, (self.w * self.h * 4) as usize) }
    }
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize) }
    }
    /// BGRA â†’ RGBA image.
    pub fn to_image(&self) -> RgbaImage {
        let mut v = self.bytes().to_vec();
        for p in v.chunks_exact_mut(4) {
            p.swap(0, 2);
            p[3] = 255;
        }
        RgbaImage::from_raw(self.w as u32, self.h as u32, v).unwrap()
    }
    pub fn from_image(img: &RgbaImage) -> Result<Dib> {
        let mut d = Dib::new(img.width() as i32, img.height() as i32)?;
        let dst = d.bytes_mut();
        for (o, s) in dst.chunks_exact_mut(4).zip(img.as_raw().chunks_exact(4)) {
            o[0] = s[2];
            o[1] = s[1];
            o[2] = s[0];
            o[3] = 255;
        }
        Ok(d)
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Capture a rectangle of the screen (physical pixels, virtual-screen coordinates).
pub fn capture_rect(r: R) -> Result<RgbaImage> {
    if r.w <= 0 || r.h <= 0 {
        return Err(anyhow!("empty capture rect"));
    }
    unsafe {
        let dib = Dib::new(r.w, r.h)?;
        let screen = GetDC(None);
        let ok = BitBlt(dib.dc, 0, 0, r.w, r.h, Some(screen), r.x, r.y, SRCCOPY | CAPTUREBLT);
        ReleaseDC(None, screen);
        ok?;
        Ok(dib.to_image())
    }
}

pub fn capture_virtual() -> Result<(RgbaImage, R)> {
    let v = virtual_screen();
    Ok((capture_rect(v)?, v))
}

pub fn window_bounds(h: HWND) -> Option<R> {
    unsafe {
        let mut r = RECT::default();
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut c_void, std::mem::size_of::<RECT>() as u32).is_err() {
            GetWindowRect(h, &mut r).ok()?;
        }
        let rr = R::from_rect(r);
        (rr.w > 0 && rr.h > 0).then_some(rr)
    }
}

fn is_cloaked(h: HWND) -> bool {
    let mut c: u32 = 0;
    unsafe {
        DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut c as *mut _ as *mut c_void, 4).is_ok() && c != 0
    }
}

pub fn window_title(h: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetWindowTextW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Visible top-level windows in z-order (topmost first), with their frame bounds.
pub fn list_windows(exclude_pid: u32) -> Vec<(isize, R)> {
    let mut out: Vec<(isize, R)> = Vec::new();
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        unsafe {
            let out = &mut *(lp.0 as *mut (Vec<(isize, R)>, u32));
            if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() || is_cloaked(h) {
                return TRUE;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid == out.1 {
                return TRUE;
            }
            let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
            if ex & WS_EX_TRANSPARENT.0 != 0 && ex & WS_EX_LAYERED.0 != 0 {
                return TRUE;
            }
            if let Some(r) = window_bounds(h) {
                if r.w > 20 && r.h > 20 {
                    out.0.push((h.0 as isize, r));
                }
            }
            TRUE
        }
    }
    let mut state = (std::mem::take(&mut out), exclude_pid);
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut state as *mut _ as isize));
    }
    state.0
}

/// Capture a window's own pixels (works even when partly covered).
pub fn capture_window(hv: isize) -> Option<(RgbaImage, R)> {
    let h = hwnd(hv);
    unsafe {
        let mut wr = RECT::default();
        GetWindowRect(h, &mut wr).ok()?;
        let full = R::from_rect(wr);
        let frame = window_bounds(h).unwrap_or(full);
        let dib = Dib::new(full.w, full.h).ok()?;
        // PW_RENDERFULLCONTENT = 2
        if !PrintWindow(h, dib.dc, PRINT_WINDOW_FLAGS(2)).as_bool() {
            return None;
        }
        let img = dib.to_image();
        // all-black result means the window doesn't support PrintWindow
        if img.as_raw().chunks_exact(4).step_by(97).all(|p| p[0] == 0 && p[1] == 0 && p[2] == 0) {
            return None;
        }
        let (ox, oy) = (frame.x - full.x, frame.y - full.y);
        let img = image::imageops::crop_imm(&img, ox.max(0) as u32, oy.max(0) as u32, frame.w as u32, frame.h as u32).to_image();
        Some((img, frame))
    }
}

pub fn foreground_window() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}

// ---------------------------------------------------------------- clipboard

fn open_clipboard() -> bool {
    for _ in 0..20 {
        if unsafe { OpenClipboard(None) }.is_ok() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    false
}

unsafe fn put_global(fmt: u32, bytes: &[u8]) -> Result<()> {
    unsafe {
        let hg = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let p = GlobalLock(hg) as *mut u8;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(hg);
        SetClipboardData(fmt, Some(HANDLE(hg.0)))?;
        Ok(())
    }
}

pub fn png_bytes(img: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    let enc = image::codecs::png::PngEncoder::new_with_quality(
        &mut out,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    );
    let _ = image::ImageEncoder::write_image(enc, img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8);
    out
}

pub fn clipboard_set_image(img: &RgbaImage) -> Result<()> {
    // CF_DIB: bottom-up 32bpp BI_RGB
    let (w, h) = (img.width() as i32, img.height() as i32);
    let hdr = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: h,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: (w * h * 4) as u32,
        ..Default::default()
    };
    let mut dib = Vec::with_capacity(40 + (w * h * 4) as usize);
    dib.extend_from_slice(unsafe {
        std::slice::from_raw_parts(&hdr as *const _ as *const u8, std::mem::size_of::<BITMAPINFOHEADER>())
    });
    let raw = img.as_raw();
    for y in (0..h as usize).rev() {
        for p in raw[y * w as usize * 4..(y + 1) * w as usize * 4].chunks_exact(4) {
            dib.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    let png = png_bytes(img);
    if !open_clipboard() {
        return Err(anyhow!("clipboard busy"));
    }
    unsafe {
        let _ = EmptyClipboard();
        let r1 = put_global(CF_DIB.0 as u32, &dib);
        let png_fmt = RegisterClipboardFormatW(w!("PNG"));
        let _ = put_global(png_fmt, &png);
        let _ = CloseClipboard();
        r1
    }
}

pub fn clipboard_set_text(s: &str) -> Result<()> {
    let w: Vec<u16> = wide(s);
    let bytes = unsafe { std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 2) };
    if !open_clipboard() {
        return Err(anyhow!("clipboard busy"));
    }
    unsafe {
        let _ = EmptyClipboard();
        let r = put_global(CF_UNICODETEXT.0 as u32, bytes);
        let _ = CloseClipboard();
        r
    }
}

unsafe fn get_global(fmt: u32) -> Option<Vec<u8>> {
    unsafe {
        let h = GetClipboardData(fmt).ok()?;
        let hg = HGLOBAL(h.0);
        let size = GlobalSize(hg);
        let p = GlobalLock(hg) as *const u8;
        if p.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(p, size).to_vec();
        let _ = GlobalUnlock(hg);
        Some(v)
    }
}

pub fn clipboard_get_image() -> Option<RgbaImage> {
    if !open_clipboard() {
        return None;
    }
    let (png, dib, files) = unsafe {
        let png_fmt = RegisterClipboardFormatW(w!("PNG"));
        let png = if IsClipboardFormatAvailable(png_fmt).is_ok() { get_global(png_fmt) } else { None };
        let dib = if png.is_none() && IsClipboardFormatAvailable(CF_DIB.0 as u32).is_ok() { get_global(CF_DIB.0 as u32) } else { None };
        let files = if png.is_none() && dib.is_none() { clipboard_files() } else { vec![] };
        let _ = CloseClipboard();
        (png, dib, files)
    };
    if let Some(p) = png {
        if let Ok(i) = image::load_from_memory(&p) {
            return Some(i.to_rgba8());
        }
    }
    if let Some(d) = dib {
        return parse_dib(&d);
    }
    files.iter().find_map(|f| image::open(f).ok().map(|i| i.to_rgba8()))
}

unsafe fn clipboard_files() -> Vec<String> {
    use windows::Win32::System::Ole::CF_HDROP;
    use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
    unsafe {
        let Ok(h) = GetClipboardData(CF_HDROP.0 as u32) else { return vec![] };
        let hd = HDROP(h.0);
        let n = DragQueryFileW(hd, u32::MAX, None);
        (0..n)
            .map(|i| {
                let mut buf = [0u16; 1024];
                let l = DragQueryFileW(hd, i, Some(&mut buf));
                String::from_utf16_lossy(&buf[..l as usize])
            })
            .collect()
    }
}

fn parse_dib(d: &[u8]) -> Option<RgbaImage> {
    if d.len() < 40 {
        return None;
    }
    let rd32 = |o: usize| i32::from_le_bytes(d[o..o + 4].try_into().unwrap());
    let rd16 = |o: usize| u16::from_le_bytes(d[o..o + 2].try_into().unwrap());
    let hsize = rd32(0) as usize;
    let w = rd32(4);
    let h = rd32(8);
    let bpp = rd16(14);
    let comp = rd32(16);
    let clr_used = rd32(32) as usize;
    let mut off = hsize;
    if comp == 3 && hsize == 40 {
        off += 12; // BI_BITFIELDS masks
    }
    if bpp <= 8 {
        off += 4 * if clr_used > 0 { clr_used } else { 1 << bpp };
    }
    let (aw, ah) = (w.unsigned_abs(), h.unsigned_abs());
    let bottom_up = h > 0;
    let stride = ((aw as usize * bpp as usize + 31) / 32) * 4;
    if bpp != 24 && bpp != 32 {
        return None;
    }
    if d.len() < off + stride * ah as usize {
        return None;
    }
    let mut img = RgbaImage::new(aw, ah);
    let mut any_alpha = false;
    for y in 0..ah as usize {
        let sy = if bottom_up { ah as usize - 1 - y } else { y };
        let row = &d[off + sy * stride..];
        for x in 0..aw as usize {
            let i = x * (bpp as usize / 8);
            let a = if bpp == 32 { row[i + 3] } else { 255 };
            any_alpha |= a != 0;
            img.put_pixel(x as u32, y as u32, image::Rgba([row[i + 2], row[i + 1], row[i], a]));
        }
    }
    if !any_alpha {
        for p in img.pixels_mut() {
            p.0[3] = 255;
        }
    }
    Some(img)
}

// ---------------------------------------------------------------- OCR

#[derive(Clone, Debug, PartialEq)]
pub struct OcrLine {
    pub text: String,
    /// median word height, in pixels of the original image
    pub height: f32,
    /// top of the line, in pixels of the original image
    pub y: f32,
    /// left edge of the line, in pixels of the original image
    pub x: f32,
}

/// A recognised word and its box, in pixels of the original image.
#[derive(Clone, Debug, PartialEq)]
pub struct OcrWord {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OcrPrep {
    pub scale: u32,
    pub invert: bool,
    pub gray: bool,
    /// margin added around the (scaled) image, in pixels
    pub pad: u32,
    /// turn into pure black text on white (threshold between background and ink)
    pub binarize: bool,
}

/// Is the background dark (light text on dark)? Judged from the image's border pixels.
pub fn dark_background(img: &RgbaImage) -> bool {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return false;
    }
    let mut lum: Vec<u32> = vec![];
    let mut push = |x: u32, y: u32| {
        let p = img.get_pixel(x, y).0;
        lum.push((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000);
    };
    for x in (0..w).step_by((w / 64).max(1) as usize) {
        push(x, 0);
        push(x, h - 1);
    }
    for y in (0..h).step_by((h / 64).max(1) as usize) {
        push(0, y);
        push(w - 1, y);
    }
    lum.sort();
    lum[lum.len() / 2] < 110
}

/// How to prepare an image for the OCR engine: it reads dark text on a light background best,
/// and wants text around 20-40 px tall.
pub fn ocr_prep_for(img: &RgbaImage, max_dim: u32) -> OcrPrep {
    let big = img.width().max(img.height());
    let scale = if img.height() < 400 && big * 3 <= max_dim {
        3
    } else if img.height() < 900 && big * 2 <= max_dim {
        2
    } else {
        1
    };
    let dark = dark_background(img);
    OcrPrep { scale, invert: dark, gray: dark, pad: 0, binarize: false }
}

pub fn ocr_prepare(img: &RgbaImage, prep: OcrPrep) -> RgbaImage {
    let mut src = if prep.scale > 1 {
        image::imageops::resize(img, img.width() * prep.scale, img.height() * prep.scale, image::imageops::FilterType::CatmullRom)
    } else {
        img.clone()
    };
    if prep.binarize {
        // Otsu threshold on luminance; ink is whichever side the border isn't
        let lum: Vec<u8> = src.pixels().map(|p| ((p.0[0] as u32 * 299 + p.0[1] as u32 * 587 + p.0[2] as u32 * 114) / 1000) as u8).collect();
        let mut hist = [0u64; 256];
        for &l in &lum {
            hist[l as usize] += 1;
        }
        let total = lum.len() as f64;
        let sum_all: f64 = hist.iter().enumerate().map(|(i, &c)| i as f64 * c as f64).sum();
        let (mut wb, mut sb, mut best, mut thr) = (0f64, 0f64, 0f64, 128u8);
        for t in 0..256 {
            wb += hist[t] as f64;
            if wb == 0.0 {
                continue;
            }
            let wf = total - wb;
            if wf == 0.0 {
                break;
            }
            sb += t as f64 * hist[t] as f64;
            let (mb, mf) = (sb / wb, (sum_all - sb) / wf);
            let between = wb * wf * (mb - mf) * (mb - mf);
            if between > best {
                best = between;
                thr = t as u8;
            }
        }
        let dark_bg = dark_background(img);
        for (p, &l) in src.pixels_mut().zip(&lum) {
            let ink = if dark_bg { l > thr } else { l <= thr };
            p.0 = if ink { [0, 0, 0, 255] } else { [255, 255, 255, 255] };
        }
    } else if prep.gray || prep.invert {
        for p in src.pixels_mut() {
            let mut l = ((p.0[0] as u32 * 299 + p.0[1] as u32 * 587 + p.0[2] as u32 * 114) / 1000) as u8;
            if prep.invert {
                l = 255 - l;
            }
            if prep.gray {
                p.0 = [l, l, l, 255];
            } else {
                p.0 = [255 - p.0[0], 255 - p.0[1], 255 - p.0[2], 255];
            }
        }
    }
    if prep.pad > 0 {
        let bg = if prep.invert || prep.binarize || !dark_background(img) { image::Rgba([255, 255, 255, 255]) } else { *src.get_pixel(0, 0) };
        let mut out = RgbaImage::from_pixel(src.width() + prep.pad * 2, src.height() + prep.pad * 2, bg);
        image::imageops::replace(&mut out, &src, prep.pad as i64, prep.pad as i64);
        return out;
    }
    src
}

/// Run the Windows OCR engine on an already-prepared image; word boxes come back divided by
/// `scale`. Call from a worker thread (it initialises COM as MTA), never from the UI thread.
pub fn ocr_words_raw(src: &RgbaImage, scale: f32) -> Result<Vec<self::OcrWord>> {
    use windows::Graphics::Imaging::*;
    use windows::Media::Ocr::*;
    use windows::Storage::Streams::*;
    use windows::Win32::System::Com::*;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let engine = OcrEngine::TryCreateFromUserProfileLanguages()
        .map_err(|_| anyhow!("No OCR engine: add a language with OCR support in Windows Settings â†’ Time & language â†’ Language"))?;
    let mut bgra = src.as_raw().clone();
    for p in bgra.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    let writer = DataWriter::new()?;
    writer.WriteBytes(&bgra)?;
    let buf = writer.DetachBuffer()?;
    let bmp = SoftwareBitmap::CreateCopyFromBuffer(&buf, BitmapPixelFormat::Bgra8, src.width() as i32, src.height() as i32)?;
    let result = engine.RecognizeAsync(&bmp)?.join()?;
    let mut out = vec![];
    for l in result.Lines()? {
        for w in l.Words()? {
            let r = w.BoundingRect()?;
            out.push(self::OcrWord { text: w.Text()?.to_string_lossy(), x: r.X / scale, y: r.Y / scale, w: r.Width / scale, h: r.Height / scale });
        }
    }
    Ok(out)
}

/// Words in reading order: grouped into rows by vertical position (so a label and its value on
/// the same row stay together), rows top to bottom, words left to right.
pub fn words_to_lines(words: &[OcrWord]) -> Vec<self::OcrLine> {
    let mut ws: Vec<&OcrWord> = words.iter().filter(|w| !w.text.trim().is_empty()).collect();
    ws.sort_by(|a, b| (a.y + a.h / 2.0).partial_cmp(&(b.y + b.h / 2.0)).unwrap());
    // rows: (centre y, max height, words)
    let mut rows: Vec<(f32, f32, Vec<&OcrWord>)> = vec![];
    for w in ws {
        let c = w.y + w.h / 2.0;
        match rows.iter_mut().find(|r| (r.0 - c).abs() <= 0.5 * r.1.max(w.h)) {
            Some(r) => {
                let n = r.2.len() as f32;
                r.0 = (r.0 * n + c) / (n + 1.0);
                r.1 = r.1.max(w.h);
                r.2.push(w);
            }
            None => rows.push((c, w.h, vec![w])),
        }
    }
    rows.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    rows.into_iter()
        .map(|(_, _, mut words)| {
            words.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap());
            let mut hs: Vec<f32> = words.iter().map(|w| w.h).collect();
            hs.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let text = words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            self::OcrLine {
                text: collapse_spaces(&text),
                height: hs[hs.len() / 2],
                y: words.iter().map(|w| w.y).fold(f32::MAX, f32::min),
                x: words.iter().map(|w| w.x).fold(f32::MAX, f32::min),
            }
        })
        .collect()
}

/// Recognise text lines with the Windows OCR engine, in reading order. The image is prepared
/// first (enlarged; light-on-dark turned into dark-on-light). Call from a worker thread.
pub fn ocr_lines_windows(img: &RgbaImage) -> Result<Vec<self::OcrLine>> {
    use windows::Media::Ocr::OcrEngine;
    let max = OcrEngine::MaxImageDimension().unwrap_or(10000);
    let prep = ocr_prep_for(img, max);
    let src = ocr_prepare(img, prep);
    let words = ocr_words_raw(&src, prep.scale as f32)?;
    Ok(words_to_lines(&words))
}

/// Lone icon glyphs the recogniser reads as "?" or "#" at the start of a line.
fn strip_icon_noise(t: &str) -> String {
    let mut words: Vec<&str> = t.split_whitespace().collect();
    while words.len() > 1 && words[0].chars().count() == 1 && "?#*".contains(words[0]) {
        words.remove(0);
    }
    words.join(" ")
}

/// Recognise text lines in reading order (rows top to bottom, left to right), with the engine
/// chosen in Settings: the built-in one (best on screen text, Latin script) or Windows OCR (any
/// language installed in Windows). Call from a worker thread, never the UI thread.
pub fn ocr_lines(img: &RgbaImage) -> Result<Vec<self::OcrLine>> {
    if crate::settings::get().ocr_engine == "windows" {
        return ocr_lines_windows(img);
    }
    // small captures read better enlarged; big ones are already large enough (and slower)
    let scale = if img.height() < 600 && img.width() < 1600 { 2 } else { 1 };
    match crate::ocr_engine::lines(img, scale) {
        Ok(lines) => {
            // the engine reads each column on its own: regroup into screen rows
            let as_words: Vec<OcrWord> = lines
                .iter()
                .map(|l| OcrWord { text: strip_icon_noise(&l.text), x: l.x, y: l.y, w: 0.0, h: l.height })
                .filter(|w| !w.text.is_empty())
                .collect();
            Ok(words_to_lines(&as_words))
        }
        Err(_) => ocr_lines_windows(img),
    }
}

/// Recognise text and join the lines.
pub fn ocr(img: &RgbaImage, keep_linebreaks: bool) -> Result<String> {
    let lines = ocr_lines(img)?;
    let sep = if keep_linebreaks { "
" } else { " " };
    Ok(lines.iter().map(|l| l.text.as_str()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(sep))
}

fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for c in s.chars() {
        if c == ' ' {
            if !prev_space {
                out.push(c);
            }
            prev_space = true;
        } else {
            out.push(c);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

pub fn decode_qr(img: &RgbaImage) -> Vec<String> {
    let gray = image::DynamicImage::ImageRgba8(img.clone()).to_luma8();
    let mut prep = rqrr::PreparedImage::prepare(gray);
    prep.detect_grids().into_iter().filter_map(|g| g.decode().ok().map(|(_, s)| s)).collect()
}

// ---------------------------------------------------------------- files & misc

pub fn local_time() -> (u16, u16, u16, u16, u16, u16, u16) {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    (t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds)
}

/// Encode and save; returns the path written.
pub fn save_image(img: &RgbaImage, path: &std::path::Path, jpeg_quality: u8) -> Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("png").to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => {
            let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
            let f = std::io::BufWriter::new(std::fs::File::create(path)?);
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(f, jpeg_quality);
            image::ImageEncoder::write_image(enc, rgb.as_raw(), rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)?;
        }
        _ => std::fs::write(path, png_bytes(img))?,
    }
    Ok(())
}

/// Heuristic for "auto" format: photos (many unique colours) â†’ jpg, UI/text â†’ png.
pub fn auto_format(img: &RgbaImage) -> &'static str {
    let mut set = std::collections::HashSet::new();
    let n = img.as_raw().len() / 4;
    let step = (n / 50_000).max(1);
    for p in img.as_raw().chunks_exact(4).step_by(step) {
        set.insert([p[0], p[1], p[2]]);
    }
    if set.len() > 20_000 { "jpg" } else { "png" }
}

pub fn save_to_folder(img: &RgbaImage) -> Result<std::path::PathBuf> {
    let s = crate::settings::get();
    let name = crate::settings::plain_stem(&s.filename_template, local_time());
    let ext = match s.format.as_str() {
        "jpg" | "jpeg" => "jpg",
        "auto" => auto_format(img),
        _ => "png",
    };
    let path = crate::settings::unique_path(std::path::Path::new(&s.save_folder), &name, ext);
    save_image(img, &path, s.jpeg_quality)?;
    Ok(path)
}

pub fn open_file_dialog(owner: isize) -> Option<std::path::PathBuf> {
    use windows::Win32::UI::Controls::Dialogs::*;
    let mut buf = [0u16; 1024];
    let filter = wide("Images\0*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp\0All files\0*.*\0");
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd(owner),
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    unsafe {
        if GetOpenFileNameW(&mut ofn).as_bool() {
            let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
            return Some(String::from_utf16_lossy(&buf[..n]).into());
        }
    }
    None
}

pub fn save_file_dialog(owner: isize, default_name: &str, folder: &str) -> Option<std::path::PathBuf> {
    use windows::Win32::UI::Controls::Dialogs::*;
    let mut buf = [0u16; 1024];
    for (i, c) in default_name.encode_utf16().take(1000).enumerate() {
        buf[i] = c;
    }
    let filter = wide("PNG image\0*.png\0JPEG image\0*.jpg\0");
    let dir = wide(folder);
    let ext = wide("png");
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd(owner),
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrInitialDir: PCWSTR(dir.as_ptr()),
        lpstrDefExt: PCWSTR(ext.as_ptr()),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    unsafe {
        if GetSaveFileNameW(&mut ofn).as_bool() {
            let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
            let mut p: std::path::PathBuf = String::from_utf16_lossy(&buf[..n]).into();
            if p.extension().is_none() {
                p.set_extension(if ofn.nFilterIndex == 2 { "jpg" } else { "png" });
            }
            return Some(p);
        }
    }
    None
}

pub fn pick_folder_dialog(owner: isize) -> Option<String> {
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::*;
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        dlg.SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        dlg.Show(Some(hwnd(owner))).ok()?;
        let item = dlg.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s
    }
}

/// Move a file to the Recycle Bin (undoable), without any UI.
pub fn recycle(path: &std::path::Path) -> Result<()> {
    use windows::Win32::UI::Shell::*;
    let mut from: Vec<u16> = path.to_string_lossy().encode_utf16().collect();
    from.extend([0, 0]);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    let r = unsafe { SHFileOperationW(&mut op) };
    if r != 0 {
        return Err(anyhow!("couldn't move {} to the Recycle Bin (code {r})", path.display()));
    }
    Ok(())
}

/// Open Explorer with the file selected.
pub fn show_in_folder(path: &std::path::Path) {
    let _ = std::process::Command::new("explorer.exe").arg(format!("/select,{}", path.display())).spawn();
}

/// Start an OLE drag of a file (so the image can be dropped into other apps).
pub fn drag_file_out(owner: isize, path: &std::path::Path) -> Result<()> {
    use windows::Win32::System::Com::IDataObject;
    use windows::Win32::System::Ole::DROPEFFECT_COPY;
    use windows::Win32::UI::Shell::*;
    unsafe {
        let wp = wide(&path.to_string_lossy());
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wp.as_ptr()), None)?;
        let data: IDataObject = item.BindToHandler(None, &BHID_DataObject)?;
        SHDoDragDrop(Some(hwnd(owner)), &data, None, DROPEFFECT_COPY)?;
    }
    Ok(())
}

/// Is Shotboat's "start at sign-in" entry present (written by Settings, the tray or the installer)?
pub fn autostart_enabled() -> bool {
    use windows::Win32::System::Registry::*;
    if !crate::profile::is_default() {
        return false;
    }
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            w!("Shotboat"),
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        )
        .is_ok()
    }
}

/// Turn start-at-sign-in on or off and remember it in the settings.
pub fn toggle_autostart(on: bool) -> Result<()> {
    set_autostart(on)?;
    let mut s = crate::settings::get();
    s.autostart = on;
    crate::settings::set(s);
    Ok(())
}

pub fn set_autostart(on: bool) -> Result<()> {
    use windows::Win32::System::Registry::*;
    if !crate::profile::is_default() {
        return Err(anyhow!("start at sign-in is only available in the default profile"));
    }
    unsafe {
        let mut key = HKEY::default();
        RegOpenKeyExW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"), Some(0), KEY_SET_VALUE, &mut key).ok()?;
        // the app's working name; its Run entry would start an old exe
        let _ = RegDeleteValueW(key, w!("WinShotter"));
        let r = if on {
            let exe = std::env::current_exe()?;
            let v = wide(&format!("\"{}\"", exe.display()));
            let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2);
            RegSetValueExW(key, w!("Shotboat"), Some(0), REG_SZ, Some(bytes)).ok()
        } else {
            let _ = RegDeleteValueW(key, w!("Shotboat"));
            Ok(())
        };
        let _ = RegCloseKey(key);
        r?;
    }
    Ok(())
}

pub const ICON_SVG: &str = include_str!("../assets/icon.svg");

/// App icon pixels (straight RGBA, sizeÃ—size), rasterised from `assets/icon.svg`.
pub fn app_icon_rgba(size: u32) -> Vec<u8> {
    use resvg::{tiny_skia, usvg};
    let Ok(tree) = usvg::Tree::from_str(ICON_SVG, &usvg::Options::default()) else {
        return vec![0; (size * size * 4) as usize];
    };
    let mut pm = tiny_skia::Pixmap::new(size, size).unwrap();
    let s = size as f32 / tree.size().width().max(tree.size().height());
    resvg::render(&tree, tiny_skia::Transform::from_scale(s, s), &mut pm.as_mut());
    let mut v = pm.data().to_vec();
    for p in v.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    v
}

/// Write a multi-size .ico of the app icon (used to embed the exe icon).
/// Sizes below 256 are classic 32-bit DIB frames (readable everywhere); 256 is PNG.
pub fn export_icon(path: &std::path::Path) -> Result<()> {
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 128, 256];
    let mut blobs: Vec<Vec<u8>> = vec![];
    for &sz in &sizes {
        let rgba = app_icon_rgba(sz);
        if sz >= 256 {
            let img = RgbaImage::from_raw(sz, sz, rgba).unwrap();
            blobs.push(png_bytes(&img));
            continue;
        }
        let mut b = Vec::new();
        let mask_stride = ((sz + 31) / 32 * 4) as usize;
        let hdr = BITMAPINFOHEADER {
            biSize: 40,
            biWidth: sz as i32,
            biHeight: (sz * 2) as i32,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: sz * sz * 4 + mask_stride as u32 * sz,
            ..Default::default()
        };
        b.extend_from_slice(unsafe { std::slice::from_raw_parts(&hdr as *const _ as *const u8, 40) });
        for y in (0..sz as usize).rev() {
            for x in 0..sz as usize {
                let i = (y * sz as usize + x) * 4;
                b.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
            }
        }
        b.extend(std::iter::repeat_n(0u8, mask_stride * sz as usize));
        blobs.push(b);
    }
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&sz, blob) in sizes.iter().zip(&blobs) {
        let d = if sz >= 256 { 0 } else { sz as u8 };
        out.extend_from_slice(&[d, d, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(blob.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += blob.len() as u32;
    }
    for blob in &blobs {
        out.extend_from_slice(blob);
    }
    std::fs::write(path, out)?;
    Ok(())
}
