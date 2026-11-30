//! Scrolling capture: frames a screen region, auto-scrolls (or lets the user scroll),
//! grabs frames on a timer and stitches them.

use crate::settings;
use crate::stitch::{Push, Stitcher};
use crate::winutil::{self, R, wide};
use image::RgbaImage;
use std::cell::RefCell;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

struct St {
    r: R,
    stitcher: Option<Stitcher>,
    auto: bool,
    /// auto-scroll direction: true = up
    reverse: bool,
    /// auto-scroll already turned around once (started at the end of the page)
    turned: bool,
    same: u32,
    nomatch: u32,
    bad_run: u32,
    done: bool,
    cancel: bool,
    full: bool,
    panel: HWND,
    scale: f32,
}

thread_local! {
    static ST: RefCell<Option<St>> = const { RefCell::new(None) };
}

const HK_ESC: i32 = 900;
const HK_ENTER: i32 = 901;

pub fn register() {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(panel_proc),
            hInstance: hinst.into(),
            lpszClassName: crate::profile::pw("ShotboatScrollPanel"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let wc2 = WNDCLASSW {
            lpfnWndProc: Some(frame_proc),
            hInstance: hinst.into(),
            lpszClassName: crate::profile::pw("ShotboatScrollFrame"),
            hbrBackground: CreateSolidBrush(COLORREF(0x006045FF)),
            ..Default::default()
        };
        RegisterClassW(&wc2);
    }
}

/// Keep our own windows out of screen grabs (Windows 10 2004+): even if one ends up over the
/// captured area, the grab shows what's behind it.
pub fn exclude_from_capture(h: HWND) {
    unsafe {
        let _ = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE);
    }
}

/// Where the control panel goes: below the area, else above, else beside it, else at the
/// bottom of the screen (it's excluded from capture anyway, but out of the way is better).
pub fn panel_position(r: R, mon: R, t: i32, pw: i32, ph: i32) -> (i32, i32) {
    let cx = (r.x + r.w / 2 - pw / 2).clamp(mon.x, (mon.x + mon.w - pw).max(mon.x));
    let cy = (r.y + r.h / 2 - ph / 2).clamp(mon.y, (mon.y + mon.h - ph).max(mon.y));
    if r.y + r.h + t + ph + 8 <= mon.y + mon.h {
        (cx, r.y + r.h + t + 6)
    } else if r.y - t - ph - 6 >= mon.y {
        (cx, r.y - t - ph - 6)
    } else if r.x + r.w + t + pw + 8 <= mon.x + mon.w {
        (r.x + r.w + t + 6, cy)
    } else if r.x - t - pw - 6 >= mon.x {
        (r.x - t - pw - 6, cy)
    } else {
        (cx, mon.y + mon.h - ph - 6)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_stays_outside_the_area_when_it_can() {
        let mon = R { x: 0, y: 0, w: 1920, h: 1080 };
        let inside = |p: (i32, i32), r: R| p.0 < r.x + r.w && p.0 + 520 > r.x && p.1 < r.y + r.h && p.1 + 44 > r.y;
        // room below
        let r = R { x: 100, y: 100, w: 800, h: 500 };
        assert!(!inside(panel_position(r, mon, 3, 520, 44), r));
        // full height, room on the right (the case that captured the panel)
        let r = R { x: 400, y: 0, w: 820, h: 1080 };
        let p = panel_position(r, mon, 3, 520, 44);
        assert!(!inside(p, r), "{p:?}");
        // full height, only room on the left
        let r = R { x: 1300, y: 0, w: 620, h: 1080 };
        assert!(!inside(panel_position(r, mon, 3, 520, 44), r));
    }
}

fn grab(r: R) -> Option<RgbaImage> {
    winutil::capture_rect(r).ok()
}

fn wheel(_r: R, reverse: bool) {
    unsafe {
        let delta: i32 = if reverse { 120 } else { -120 };
        let inp = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT { mouseData: delta as u32, dwFlags: MOUSEEVENTF_WHEEL, ..Default::default() },
            },
        };
        SendInput(&[inp, inp], std::mem::size_of::<INPUT>() as i32);
    }
}

pub fn run(r: R) -> Option<RgbaImage> {
    let s = settings::get();
    // let the overlay disappear from the screen before grabbing frame 0
    std::thread::sleep(std::time::Duration::from_millis(180));
    let first = grab(r)?;
    if let Ok(dir) = std::env::var("SHOTBOAT_DUMP_FRAMES") {
        let _ = std::fs::create_dir_all(&dir);
        let _ = first.save(std::path::Path::new(&dir).join("first.png"));
    }
    let scale = winutil::dpi_scale_at(r.x, r.y);
    let t = (3.0 * scale).max(2.0) as i32;
    let mut frames = vec![];
    unsafe {
        let mk = |x, y, w, h| {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOACTIVATE,
                crate::profile::pw("ShotboatScrollFrame"),
                w!(""),
                WS_POPUP,
                x,
                y,
                w,
                h,
                None,
                None,
                None,
                None,
            )
            .ok()
        };
        for (x, y, w, h) in [
            (r.x - t, r.y - t, r.w + 2 * t, t),
            (r.x - t, r.y + r.h, r.w + 2 * t, t),
            (r.x - t, r.y, t, r.h),
            (r.x + r.w, r.y, t, r.h),
        ] {
            if let Some(h) = mk(x, y, w, h) {
                let _ = SetLayeredWindowAttributes(h, COLORREF(0), 230, LWA_ALPHA);
                let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                exclude_from_capture(h);
                frames.push(h);
            }
        }
        // control panel just outside the region
        let (mon, _) = winutil::monitor_at(r.x + r.w / 2, r.y + r.h / 2);
        let pw = (520.0 * scale) as i32;
        let ph = (44.0 * scale) as i32;
        let (px, py) = panel_position(r, mon, t, pw, ph);
        let panel = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            crate::profile::pw("ShotboatScrollPanel"),
            w!("Scrolling capture"),
            WS_POPUP,
            px,
            py,
            pw,
            ph,
            None,
            None,
            None,
            None,
        )
        .ok()?;
        let rgn = CreateRoundRectRgn(0, 0, pw + 1, ph + 1, ph / 2, ph / 2);
        SetWindowRgn(panel, Some(rgn), true);
        ST.with(|st| {
            *st.borrow_mut() = Some(St {
                r,
                stitcher: Some(Stitcher::new(first, s.max_scroll_height.max(1000))),
                auto: s.scroll_auto,
                reverse: s.scroll_reverse,
                turned: false,
                same: 0,
                nomatch: 0,
                bad_run: 0,
                done: false,
                cancel: false,
                full: false,
                panel,
                scale,
            })
        });
        let _ = RegisterHotKey(Some(panel), HK_ESC, MOD_NOREPEAT, VK_ESCAPE.0 as u32);
        let _ = RegisterHotKey(Some(panel), HK_ENTER, MOD_NOREPEAT, VK_RETURN.0 as u32);
        exclude_from_capture(panel);
        let _ = ShowWindow(panel, SW_SHOWNOACTIVATE);
        SetTimer(Some(panel), 1, 160, None);
        if s.scroll_auto {
            let _ = SetCursorPos(r.x + r.w / 2, r.y + r.h / 2);
            wheel(r, s.scroll_reverse);
        }
        let mut msg = MSG::default();
        loop {
            let done = ST.with(|st| st.borrow().as_ref().map(|x| x.done).unwrap_or(true));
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
        let _ = KillTimer(Some(panel), 1);
        let _ = UnregisterHotKey(Some(panel), HK_ESC);
        let _ = UnregisterHotKey(Some(panel), HK_ENTER);
        let _ = DestroyWindow(panel);
        for f in frames {
            let _ = DestroyWindow(f);
        }
    }
    let st = ST.with(|st| st.borrow_mut().take())?;
    if st.cancel {
        return None;
    }
    let img = st.stitcher?.finish();
    let mut note = format!("Scrolling capture: {} × {}", img.width(), img.height());
    if st.full {
        note.push_str(" · height limit reached");
    }
    if st.nomatch > 2 {
        note.push_str(" · some frames didn't match (scroll slower)");
    }
    crate::shell::show_toast(&note);
    Some(img)
}

fn tick() {
    ST.with(|st| {
        let mut b = st.borrow_mut();
        let Some(s) = b.as_mut() else { return };
        let Some(frame) = grab(s.r) else { return };
        if let Ok(dir) = std::env::var("SHOTBOAT_DUMP_FRAMES") {
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _ = std::fs::create_dir_all(&dir);
            let _ = frame.save(std::path::Path::new(&dir).join(format!("frame{n:03}.png")));
        }
        let res = s.stitcher.as_mut().map(|x| x.push(frame));
        crate::log(&format!("scroll frame: {res:?} (total {}px, up={})", s.stitcher.as_ref().map(|x| x.out_h).unwrap_or(0), s.stitcher.as_ref().is_some_and(|x| x.scrolling_up())));
        match res {
            Some(Push::Added(_)) => {
                s.same = 0;
                s.bad_run = 0;
            }
            Some(Push::Same) => s.same += 1,
            Some(Push::NoMatch) => {
                s.nomatch += 1;
                s.bad_run += 1;
            }
            Some(Push::Full) => {
                s.full = true;
                s.done = true;
            }
            None => {}
        }
        if s.auto && s.same >= 3 && !s.turned {
            // nothing moves: we're at the end in this direction (e.g. started at the newest
            // messages of a chat), so scroll the other way once before stopping
            s.reverse = !s.reverse;
            s.turned = true;
            s.same = 0;
        } else if s.auto && (s.same >= 6 || s.bad_run >= 8) {
            s.done = true; // reached the end
        }
        if s.auto && !s.done {
            wheel(s.r, s.reverse);
        }
        unsafe {
            let _ = InvalidateRect(Some(s.panel), None, false);
        }
    });
}

fn buttons(w: i32, h: i32, scale: f32) -> [(RECT, &'static str); 3] {
    let bw = (86.0 * scale) as i32;
    let pad = (6.0 * scale) as i32;
    let done = RECT { left: w - bw - pad, top: pad, right: w - pad, bottom: h - pad };
    let cancel = RECT { left: done.left - bw - pad, top: pad, right: done.left - pad, bottom: h - pad };
    let auto = RECT { left: cancel.left - bw - pad, top: pad, right: cancel.left - pad, bottom: h - pad };
    [(auto, "auto"), (cancel, "Cancel"), (done, "Done")]
}

unsafe extern "system" fn panel_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_TIMER => {
                tick();
                LRESULT(0)
            }
            WM_HOTKEY => {
                ST.with(|st| {
                    if let Some(s) = st.borrow_mut().as_mut() {
                        s.done = true;
                        s.cancel = wp.0 as i32 == HK_ESC;
                    }
                });
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_LBUTTONDOWN => {
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
                let mut rc = RECT::default();
                let _ = GetClientRect(h, &mut rc);
                ST.with(|st| {
                    if let Some(s) = st.borrow_mut().as_mut() {
                        for (r, name) in buttons(rc.right, rc.bottom, s.scale) {
                            if x >= r.left && x < r.right && y >= r.top && y < r.bottom {
                                match name {
                                    "Done" => s.done = true,
                                    "Cancel" => {
                                        s.done = true;
                                        s.cancel = true;
                                    }
                                    _ => {
                                        s.auto = !s.auto;
                                        s.same = 0;
                                    }
                                }
                            }
                        }
                    }
                });
                let _ = InvalidateRect(Some(h), None, false);
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(h, &mut rc);
                let info = ST.with(|st| st.borrow().as_ref().map(|s| (s.auto, s.stitcher.as_ref().map(|x| x.out_h).unwrap_or(0), s.scale)));
                let (auto, hgt, scale) = info.unwrap_or((false, 0, 1.0));
                let bg = CreateSolidBrush(COLORREF(0x00241E1C));
                FillRect(dc, &rc, bg);
                let _ = DeleteObject(bg.into());
                let font = CreateFontW(-((13.0 * scale) as i32), 0, 0, 0, FW_SEMIBOLD.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
                let old = SelectObject(dc, font.into());
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, COLORREF(0x00FFFFFF));
                let label = if auto { format!("Auto-scrolling… {hgt}px") } else { format!("Scroll now… {hgt}px · Enter: done") };
                let mut t = wide(&label);
                t.pop();
                let mut tr = RECT { left: (14.0 * scale) as i32, ..rc };
                DrawTextW(dc, &mut t, &mut tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
                for (r, name) in buttons(rc.right, rc.bottom, scale) {
                    let col = match name {
                        "Done" => 0x006045FF,
                        _ => 0x00504844,
                    };
                    let br = CreateSolidBrush(COLORREF(col));
                    FillRect(dc, &r, br);
                    let _ = DeleteObject(br.into());
                    let n = if name == "auto" { if auto { "Manual" } else { "Auto" } } else { name };
                    let mut nt = wide(n);
                    nt.pop();
                    let mut rr = r;
                    DrawTextW(dc, &mut nt, &mut rr, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                }
                SelectObject(dc, old);
                let _ = DeleteObject(font.into());
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}

unsafe extern "system" fn frame_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}
