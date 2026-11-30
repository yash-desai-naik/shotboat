//! Frozen-screen area/window selector with magnifier lens, pointer cross, colour readout,
//! cursor slow-down, keyboard nudging and window snapping.

use crate::measure;
use crate::settings;
use crate::winutil::{self, Dib, R, wide};
use image::RgbaImage;
use std::cell::RefCell;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Capture,
    Window,
    Ocr,
    Scroll,
}

pub enum Sel {
    Area(RgbaImage, R),
    /// image, frame rect, window handle
    Window(RgbaImage, R, isize),
}

struct St {
    v: R,
    img: RgbaImage,
    bright: Dib,
    dim: Dib,
    back: Dib,
    wins: Vec<(isize, R)>,
    purpose: Purpose,
    window_mode: bool,
    cur: (i32, i32),
    start: Option<(i32, i32)>,
    lens: bool,
    zoom: bool,
    slow: Option<(f64, f64)>,
    last_pt: (i32, i32),
    done: bool,
    result: Option<Sel>,
    scale: f32,
    /// a button press started inside this overlay (ignore a stray release)
    down: bool,
}

thread_local! {
    static ST: RefCell<Option<St>> = const { RefCell::new(None) };
}

pub fn register() {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc_),
            hInstance: hinst.into(),
            lpszClassName: crate::profile::pw("ShotboatOverlay"),
            hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
    }
}

pub fn select(purpose: Purpose) -> Option<Sel> {
    let (img, v) = winutil::capture_virtual().ok()?;
    let wins = winutil::list_windows(std::process::id());
    let bright = Dib::from_image(&img).ok()?;
    let mut dim = Dib::from_image(&img).ok()?;
    for p in dim.bytes_mut().chunks_exact_mut(4) {
        p[0] = (p[0] as u16 * 140 / 255) as u8;
        p[1] = (p[1] as u16 * 140 / 255) as u8;
        p[2] = (p[2] as u16 * 140 / 255) as u8;
    }
    let back = Dib::new(v.w, v.h).ok()?;
    let (cx, cy) = winutil::cursor_pos();
    let scale = winutil::dpi_scale_at(cx, cy);
    unsafe {
        let h = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            crate::profile::pw("ShotboatOverlay"),
            w!("Shotboat capture"),
            WS_POPUP,
            v.x,
            v.y,
            v.w,
            v.h,
            None,
            None,
            None,
            None,
        )
        .ok()?;
        ST.with(|s| {
            *s.borrow_mut() = Some(St {
                v,
                img,
                bright,
                dim,
                back,
                wins,
                purpose,
                window_mode: purpose == Purpose::Window,
                cur: (cx - v.x, cy - v.y),
                start: None,
                lens: settings::get().show_lens,
                zoom: false,
                slow: None,
                last_pt: (cx - v.x, cy - v.y),
                done: false,
                result: None,
                scale,
                down: false,
            })
        });
        let _ = ShowWindow(h, SW_SHOW);
        let _ = SetForegroundWindow(h);
        let _ = SetFocus(Some(h));
        let mut msg = MSG::default();
        loop {
            let done = ST.with(|s| s.borrow().as_ref().map(|x| x.done).unwrap_or(true));
            if done {
                break;
            }
            if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                PostQuitMessage(msg.wParam.0 as i32);
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = DestroyWindow(h);
    }
    ST.with(|s| s.borrow_mut().take()).and_then(|s| s.result)
}

impl St {
    fn hovered(&self) -> Option<(isize, R)> {
        let (sx, sy) = (self.cur.0 + self.v.x, self.cur.1 + self.v.y);
        self.wins.iter().find(|(_, r)| r.contains(sx, sy)).and_then(|(h, r)| r.intersect(&self.v).map(|r| (*h, r)))
    }

    /// Selection rectangle in client coordinates (inclusive of the pixel under the cursor).
    fn sel_rect(&self) -> Option<R> {
        let (sx, sy) = self.start?;
        let (mut cx, mut cy) = self.cur;
        if unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0 {
            let side = (cx - sx).abs().max((cy - sy).abs());
            cx = sx + side * (cx - sx).signum().max(if cx == sx { 1 } else { -1 });
            cy = sy + side * (cy - sy).signum().max(if cy == sy { 1 } else { -1 });
        }
        let x0 = sx.min(cx);
        let y0 = sy.min(cy);
        let x1 = sx.max(cx) + 1;
        let y1 = sy.max(cy) + 1;
        R { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }.intersect(&R { x: 0, y: 0, w: self.v.w, h: self.v.h })
    }

    fn crop(&self, r: R) -> RgbaImage {
        image::imageops::crop_imm(&self.img, r.x as u32, r.y as u32, r.w as u32, r.h as u32).to_image()
    }

    fn finish_rect(&mut self, r: R) {
        let img = self.crop(r);
        self.result = Some(Sel::Area(img, R { x: r.x + self.v.x, y: r.y + self.v.y, ..r }));
        self.done = true;
    }

    fn finish_window(&mut self, hv: isize, r: R) {
        if matches!(self.purpose, Purpose::Capture | Purpose::Window) {
            if let Some((img, frame)) = winutil::capture_window(hv) {
                self.result = Some(Sel::Window(img, frame, hv));
                self.done = true;
                return;
            }
        }
        let local = R { x: r.x - self.v.x, y: r.y - self.v.y, ..r };
        self.finish_rect(local);
    }

    fn pixel(&self, x: i32, y: i32) -> [u8; 3] {
        let x = x.clamp(0, self.v.w - 1) as u32;
        let y = y.clamp(0, self.v.h - 1) as u32;
        measure::px(&self.img, x, y)
    }

    fn set_cursor_client(&mut self, x: i32, y: i32) {
        let x = x.clamp(0, self.v.w - 1);
        let y = y.clamp(0, self.v.h - 1);
        self.cur = (x, y);
        self.last_pt = (x, y);
        if self.slow.is_some() {
            self.slow = Some((x as f64, y as f64));
        }
        unsafe {
            let _ = SetCursorPos(x + self.v.x, y + self.v.y);
        }
    }
}

fn font(px: f32, bold: bool) -> HFONT {
    unsafe {
        CreateFontW(
            -(px as i32),
            0,
            0,
            0,
            if bold { FW_SEMIBOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        )
    }
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

unsafe fn fill(dc: HDC, r: RECT, c: COLORREF) {
    unsafe {
        let br = CreateSolidBrush(c);
        FillRect(dc, &r, br);
        let _ = DeleteObject(br.into());
    }
}

/// A small pointer cross: four short white arms with a dark outline, and a gap in the middle so
/// the pixel under the pointer stays visible. Readable on light and dark screens alike.
unsafe fn cross(dc: HDC, cx: i32, cy: i32, scale: f32) {
    unsafe {
        let gap = (4.0 * scale).round().max(3.0) as i32;
        let len = (9.0 * scale).round().max(7.0) as i32;
        let arms = [
            RECT { left: cx - gap - len, top: cy, right: cx - gap, bottom: cy + 1 },
            RECT { left: cx + gap + 1, top: cy, right: cx + gap + 1 + len, bottom: cy + 1 },
            RECT { left: cx, top: cy - gap - len, right: cx + 1, bottom: cy - gap },
            RECT { left: cx, top: cy + gap + 1, right: cx + 1, bottom: cy + gap + 1 + len },
        ];
        for a in arms {
            fill(dc, RECT { left: a.left - 1, top: a.top - 1, right: a.right + 1, bottom: a.bottom + 1 }, rgb(20, 20, 24));
        }
        for a in arms {
            fill(dc, a, rgb(255, 255, 255));
        }
    }
}

unsafe fn frame(dc: HDC, r: RECT, c: COLORREF, t: i32) {
    unsafe {
        fill(dc, RECT { left: r.left, top: r.top, right: r.right, bottom: r.top + t }, c);
        fill(dc, RECT { left: r.left, top: r.bottom - t, right: r.right, bottom: r.bottom }, c);
        fill(dc, RECT { left: r.left, top: r.top, right: r.left + t, bottom: r.bottom }, c);
        fill(dc, RECT { left: r.right - t, top: r.top, right: r.right, bottom: r.bottom }, c);
    }
}

unsafe fn text_pill(dc: HDC, text: &str, x: i32, y: i32, f: HFONT, scale: f32, clamp: R) -> RECT {
    unsafe {
        let old = SelectObject(dc, f.into());
        let wt: Vec<u16> = text.encode_utf16().collect();
        let mut sz = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, &wt, &mut sz);
        let (px, py) = ((8.0 * scale) as i32, (4.0 * scale) as i32);
        let w = sz.cx + px * 2;
        let h = sz.cy + py * 2;
        let x = x.clamp(clamp.x, clamp.x + clamp.w - w);
        let y = y.clamp(clamp.y, clamp.y + clamp.h - h);
        let r = RECT { left: x, top: y, right: x + w, bottom: y + h };
        let br = CreateSolidBrush(rgb(24, 24, 28));
        let pen = CreatePen(PS_SOLID, 1, rgb(80, 80, 90));
        let ob = SelectObject(dc, br.into());
        let op = SelectObject(dc, pen.into());
        let rad = (8.0 * scale) as i32;
        let _ = RoundRect(dc, r.left, r.top, r.right, r.bottom, rad, rad);
        SelectObject(dc, ob);
        SelectObject(dc, op);
        let _ = DeleteObject(br.into());
        let _ = DeleteObject(pen.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, rgb(255, 255, 255));
        let _ = TextOutW(dc, x + px, y + py, &wt);
        SelectObject(dc, old);
        r
    }
}

fn paint(st: &St, dc_out: HDC) {
    unsafe {
        let dc = st.back.dc;
        let (vw, vh) = (st.v.w, st.v.h);
        let _ = BitBlt(dc, 0, 0, vw, vh, Some(st.dim.dc), 0, 0, SRCCOPY);
        let accent = rgb(255, 69, 96);
        let f = font(13.0 * st.scale, true);
        let fs = font(12.0 * st.scale, false);
        let (cx, cy) = st.cur;
        let (mon, _) = winutil::monitor_at(cx + st.v.x, cy + st.v.y);
        let mon_l = R { x: mon.x - st.v.x, y: mon.y - st.v.y, ..mon };
        let sel = st.sel_rect().filter(|r| r.w > 2 || r.h > 2);
        let mut info_size: Option<(i32, i32)> = None;
        if let Some(r) = sel {
            let _ = BitBlt(dc, r.x, r.y, r.w, r.h, Some(st.bright.dc), r.x, r.y, SRCCOPY);
            frame(dc, RECT { left: r.x - 1, top: r.y - 1, right: r.x + r.w + 1, bottom: r.y + r.h + 1 }, rgb(255, 255, 255), 1);
            info_size = Some((r.w, r.h));
            let label = format!("{} × {}", r.w, r.h);
            let ly = if r.y + r.h + (30.0 * st.scale) as i32 > mon_l.y + mon_l.h { r.y - (30.0 * st.scale) as i32 } else { r.y + r.h + (6.0 * st.scale) as i32 };
            text_pill(dc, &label, r.x, ly, f, st.scale, mon_l);
        } else if let Some((hv, r)) = st.hovered() {
            let lr = R { x: r.x - st.v.x, y: r.y - st.v.y, ..r };
            if st.window_mode {
                let _ = BitBlt(dc, lr.x, lr.y, lr.w, lr.h, Some(st.bright.dc), lr.x, lr.y, SRCCOPY);
                frame(dc, RECT { left: lr.x, top: lr.y, right: lr.x + lr.w, bottom: lr.y + lr.h }, accent, (3.0 * st.scale) as i32);
                let title = winutil::window_title(winutil::hwnd(hv));
                let t: String = title.chars().take(60).collect();
                text_pill(dc, &format!("{t}  ·  {} × {}", lr.w, lr.h), lr.x + 8, lr.y + 8, f, st.scale, mon_l);
            } else {
                frame(dc, RECT { left: lr.x, top: lr.y, right: lr.x + lr.w, bottom: lr.y + lr.h }, rgb(150, 150, 160), 1);
            }
        }
        if !st.window_mode {
            cross(dc, cx, cy, st.scale);
        }
        // hint
        let purpose = match st.purpose {
            Purpose::Capture => "Capture",
            Purpose::Window => "Window",
            Purpose::Ocr => "Copy text (OCR)",
            Purpose::Scroll => "Scrolling capture: select the area that scrolls",
        };
        let hint = if st.window_mode {
            format!("{purpose} · click a window · Space: area mode · Esc: cancel")
        } else {
            format!("{purpose} · drag an area · click: window · Space: window mode · Enter: whole screen · L: magnifier · Z: zoom · Ctrl: slow · arrows: nudge · Esc")
        };
        text_pill(dc, &hint, mon_l.x + mon_l.w / 2 - (330.0 * st.scale) as i32, mon_l.y + (14.0 * st.scale) as i32, fs, st.scale, mon_l);

        // Holding Z shows the zoomed lens even while the lens is off.
        if (st.lens || st.zoom) && !st.window_mode {
            let (n, cell) = if st.zoom { (41, (12.0 * st.scale) as i32) } else { (15, (9.0 * st.scale) as i32) };
            let size = n * cell;
            let gap = (26.0 * st.scale) as i32;
            let info_h = (if info_size.is_some() { 62.0 } else { 44.0 } * st.scale) as i32;
            let mut lx = cx + gap;
            let mut ly = cy + gap;
            if lx + size > mon_l.x + mon_l.w {
                lx = cx - gap - size;
            }
            if ly + size + info_h > mon_l.y + mon_l.h {
                ly = cy - gap - size - info_h;
            }
            SetStretchBltMode(dc, COLORONCOLOR);
            let _ = StretchBlt(dc, lx, ly, size, size, Some(st.bright.dc), cx - n / 2, cy - n / 2, n, n, SRCCOPY);
            if !st.zoom {
                let pen = CreatePen(PS_SOLID, 1, rgb(70, 70, 70));
                let op = SelectObject(dc, pen.into());
                for i in 1..n {
                    let _ = MoveToEx(dc, lx + i * cell, ly, None);
                    let _ = LineTo(dc, lx + i * cell, ly + size);
                    let _ = MoveToEx(dc, lx, ly + i * cell, None);
                    let _ = LineTo(dc, lx + size, ly + i * cell);
                }
                SelectObject(dc, op);
                let _ = DeleteObject(pen.into());
            }
            let c0 = lx + (n / 2) * cell;
            let r0 = ly + (n / 2) * cell;
            frame(dc, RECT { left: c0 - 1, top: r0 - 1, right: c0 + cell + 1, bottom: r0 + cell + 1 }, rgb(0, 0, 0), 1);
            frame(dc, RECT { left: c0, top: r0, right: c0 + cell, bottom: r0 + cell }, rgb(255, 255, 255), 1);
            frame(dc, RECT { left: lx - 2, top: ly - 2, right: lx + size + 2, bottom: ly + size + 2 }, rgb(255, 255, 255), 2);
            // info box
            let ib = RECT { left: lx - 2, top: ly + size + 2, right: lx + size + 2, bottom: ly + size + 2 + info_h };
            fill(dc, ib, rgb(24, 24, 28));
            let c = st.pixel(cx, cy);
            let sw = (14.0 * st.scale) as i32;
            let pad = (8.0 * st.scale) as i32;
            fill(dc, RECT { left: ib.left + pad, top: ib.top + pad, right: ib.left + pad + sw, bottom: ib.top + pad + sw }, rgb(c[0], c[1], c[2]));
            frame(dc, RECT { left: ib.left + pad, top: ib.top + pad, right: ib.left + pad + sw, bottom: ib.top + pad + sw }, rgb(255, 255, 255), 1);
            let old = SelectObject(dc, f.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, rgb(255, 255, 255));
            let fmt = settings::get().color_format;
            let line1: Vec<u16> = measure::fmt_color(c, fmt).encode_utf16().collect();
            let _ = TextOutW(dc, ib.left + pad * 2 + sw, ib.top + pad - (2.0 * st.scale) as i32, &line1);
            SelectObject(dc, fs.into());
            SetTextColor(dc, rgb(180, 180, 190));
            let mut l2 = format!("{}, {}", cx + st.v.x - mon.x, cy + st.v.y - mon.y);
            if let Some((w, h)) = info_size {
                l2 = format!("{l2}   ·   {w} × {h}");
            }
            let line2: Vec<u16> = l2.encode_utf16().collect();
            let _ = TextOutW(dc, ib.left + pad, ib.top + pad + sw + (4.0 * st.scale) as i32, &line2);
            SelectObject(dc, old);
        }
        let _ = DeleteObject(f.into());
        let _ = DeleteObject(fs.into());
        let _ = BitBlt(dc_out, 0, 0, vw, vh, Some(dc), 0, 0, SRCCOPY);
    }
}

fn with<T>(f: impl FnOnce(&mut St) -> T) -> Option<T> {
    ST.with(|s| s.borrow_mut().as_mut().map(f))
}

unsafe extern "system" fn proc_(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let pt = || ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
        let invalidate = || {
            let _ = InvalidateRect(Some(h), None, false);
        };
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                ST.with(|s| {
                    if let Some(st) = s.borrow().as_ref() {
                        paint(st, dc);
                    }
                });
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_SETCURSOR => {
                let wm = with(|s| s.window_mode).unwrap_or(false);
                if wm {
                    SetCursor(LoadCursorW(None, IDC_HAND).ok());
                } else {
                    SetCursor(None);
                }
                LRESULT(1)
            }
            WM_MOUSEMOVE => {
                let p = pt();
                with(|s| {
                    let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                    if ctrl {
                        let d = (p.0 - s.last_pt.0, p.1 - s.last_pt.1);
                        if d == (0, 0) {
                            return;
                        }
                        let base = s.slow.unwrap_or((s.cur.0 as f64, s.cur.1 as f64));
                        let np = (base.0 + d.0 as f64 * 0.2, base.1 + d.1 as f64 * 0.2);
                        s.slow = Some(np);
                        let (nx, ny) = (np.0.round() as i32, np.1.round() as i32);
                        s.cur = (nx.clamp(0, s.v.w - 1), ny.clamp(0, s.v.h - 1));
                        s.last_pt = s.cur;
                        let _ = SetCursorPos(s.cur.0 + s.v.x, s.cur.1 + s.v.y);
                    } else {
                        s.slow = None;
                        s.cur = p;
                        s.last_pt = p;
                    }
                });
                invalidate();
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let p = pt();
                with(|s| {
                    s.down = true;
                    s.cur = p;
                    s.last_pt = p;
                    if !s.window_mode {
                        s.start = Some(s.cur);
                    }
                    crate::log(&format!("overlay down {:?}", s.cur));
                });
                SetCapture(h);
                invalidate();
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                let p = pt();
                with(|s| {
                    if !s.down {
                        crate::log("overlay: ignoring a release without a press");
                        return;
                    }
                    s.down = false;
                    if s.slow.is_none() {
                        s.cur = p;
                    }
                    crate::log(&format!("overlay up {:?} start {:?}", s.cur, s.start));
                    let dragged = s.start.map(|st| (st.0 - s.cur.0).abs() > 3 || (st.1 - s.cur.1).abs() > 3).unwrap_or(false);
                    if dragged && !s.window_mode {
                        if let Some(r) = s.sel_rect() {
                            s.finish_rect(r);
                        }
                    } else if let Some((hv, r)) = s.hovered() {
                        s.finish_window(hv, r);
                    } else {
                        s.start = None;
                    }
                });
                invalidate();
                LRESULT(0)
            }
            WM_RBUTTONDOWN => {
                with(|s| {
                    if s.start.is_some() {
                        s.start = None;
                    } else {
                        s.done = true;
                    }
                });
                invalidate();
                LRESULT(0)
            }
            WM_ACTIVATE => {
                if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                    with(|s| s.done = true);
                }
                LRESULT(0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = wp.0 as u16;
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let step = if shift { 10 } else { 1 };
                with(|s| match VIRTUAL_KEY(vk) {
                    VK_ESCAPE => s.done = true,
                    VK_SPACE => {
                        s.window_mode = !s.window_mode;
                        s.start = None;
                    }
                    VK_RETURN => {
                        if let Some(r) = s.sel_rect() {
                            s.finish_rect(r);
                        } else if s.window_mode {
                            if let Some((hv, r)) = s.hovered() {
                                s.finish_window(hv, r);
                            }
                        } else {
                            let (mon, _) = winutil::monitor_at(s.cur.0 + s.v.x, s.cur.1 + s.v.y);
                            let r = R { x: mon.x - s.v.x, y: mon.y - s.v.y, ..mon };
                            if let Some(r) = r.intersect(&R { x: 0, y: 0, w: s.v.w, h: s.v.h }) {
                                s.finish_rect(r);
                            }
                        }
                    }
                    VK_TAB => {
                        let (x, y) = s.cur;
                        let c = if shift { measure::darkest(&s.img, x as u32, y as u32, 20) } else { s.pixel(x, y) };
                        let t = measure::fmt_color(c, settings::get().color_format);
                        if winutil::clipboard_set_text(&t).is_ok() {
                            crate::shell::show_toast(&format!("Colour copied: {t}"));
                        }
                    }
                    VK_L => {
                        s.lens = !s.lens;
                        let mut cfg = settings::get();
                        cfg.show_lens = s.lens;
                        settings::set(cfg);
                    }
                    VK_Z => s.zoom = true,
                    VK_LEFT | VK_A => s.set_cursor_client(s.cur.0 - step, s.cur.1),
                    VK_RIGHT | VK_D => s.set_cursor_client(s.cur.0 + step, s.cur.1),
                    VK_UP | VK_W => s.set_cursor_client(s.cur.0, s.cur.1 - step),
                    VK_DOWN | VK_S => s.set_cursor_client(s.cur.0, s.cur.1 + step),
                    _ => {}
                });
                invalidate();
                LRESULT(0)
            }
            WM_KEYUP => {
                if VIRTUAL_KEY(wp.0 as u16) == VK_Z {
                    with(|s| s.zoom = false);
                }
                invalidate();
                LRESULT(0)
            }
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}

#[allow(dead_code)]
fn _unused() -> Vec<u16> {
    wide("")
}
