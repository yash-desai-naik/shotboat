//! The resident "shell" thread: tray icon, global hotkeys, capture dispatch,
//! toasts and pinned screenshots. Everything here runs on one Win32 thread.

use crate::context::{self, Ctx};
use crate::library;
use crate::overlay::{self, Purpose, Sel};
use crate::winutil::{self, Dib, R, hwnd, wide};
use crate::{AppMsg, send_app, settings};
use image::RgbaImage;
use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Area,
    Fullscreen,
    Window,
    ActiveWindow,
    Scrolling,
    Repeat,
    Ocr,
    Delayed(u32),
    Clipboard,
    Show,
    OpenFile,
    Settings,
    Library,
}

pub enum Cmd {
    Capture(Mode),
    Pin { img: RgbaImage, at: Option<(i32, i32)> },
    Toast(String),
    ReloadHotkeys,
    Quit,
}

const WM_APP_CMD: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
const WM_APP_QUIT: u32 = WM_APP + 3;

/// Ask a running instance to quit. Returns true if one was found.
pub fn quit_existing_instance() -> bool {
    unsafe {
        match FindWindowW(crate::profile::pw("ShotboatShell"), None) {
            Ok(h) if !h.is_invalid() => PostMessageW(Some(h), WM_APP_QUIT, WPARAM(0), LPARAM(0)).is_ok(),
            _ => false,
        }
    }
}

static TX: OnceLock<Mutex<Sender<Cmd>>> = OnceLock::new();
static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
pub static EDITOR_HWND: AtomicIsize = AtomicIsize::new(0);

pub fn send(c: Cmd) {
    if let Some(tx) = TX.get() {
        let _ = tx.lock().unwrap().send(c);
        let h = MAIN_HWND.load(Ordering::SeqCst);
        if h != 0 {
            unsafe {
                let _ = PostMessageW(Some(hwnd(h)), WM_APP_CMD, WPARAM(0), LPARAM(0));
            }
        }
    }
}

pub fn toast(s: impl Into<String>) {
    send(Cmd::Toast(s.into()));
}

/// Ask an already-running instance to show its editor. Returns true if one was found.
pub fn signal_existing_instance(file: Option<&str>) -> bool {
    unsafe {
        if let Ok(h) = FindWindowW(crate::profile::pw("ShotboatShell"), None) {
            if !h.is_invalid() {
                match file {
                    Some(f) => {
                        let w: Vec<u16> = wide(f);
                        let cds = windows::Win32::System::DataExchange::COPYDATASTRUCT {
                            dwData: 0x5753,
                            cbData: (w.len() * 2) as u32,
                            lpData: w.as_ptr() as *mut _,
                        };
                        SendMessageW(h, WM_COPYDATA, Some(WPARAM(0)), Some(LPARAM(&cds as *const _ as isize)));
                    }
                    None => {
                        let _ = PostMessageW(Some(h), WM_TRAY, WPARAM(0), LPARAM(WM_LBUTTONDBLCLK as isize));
                    }
                }
                return true;
            }
        }
    }
    false
}

pub fn open_path(path: &str) {
    match image::open(path) {
        Ok(img) => send_app_open_file(img.to_rgba8(), path),
        Err(e) => show_toast(&format!("Can't open {path}: {e}")),
    }
}

struct Shell {
    rx: Receiver<Cmd>,
    hotkeys: Vec<(i32, Mode)>,
    busy: bool,
    last_rect: Option<R>,
    taskbar_created: u32,
    icon: HICON,
}

thread_local! {
    static PENDING_OPEN: RefCell<Option<String>> = const { RefCell::new(None) };
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
}

pub fn spawn() {
    let (tx, rx) = channel();
    TX.set(Mutex::new(tx)).ok();
    std::thread::Builder::new()
        .name("shell".into())
        .spawn(move || run(rx))
        .expect("spawn shell");
    // wait until the shell window exists so early sends are not lost
    for _ in 0..200 {
        if MAIN_HWND.load(Ordering::SeqCst) != 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn register_class(name: PCWSTR, proc_: WNDPROC, style: WNDCLASS_STYLES, cursor: PCWSTR) {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSW {
            style,
            lpfnWndProc: proc_,
            hInstance: hinst.into(),
            lpszClassName: name,
            hCursor: LoadCursorW(None, cursor).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
    }
}

pub fn make_icon(size: u32) -> HICON {
    let rgba = winutil::app_icon_rgba(size);
    unsafe {
        let Ok(mut dib) = Dib::new(size as i32, size as i32) else { return HICON::default() };
        for (o, s) in dib.bytes_mut().chunks_exact_mut(4).zip(rgba.chunks_exact(4)) {
            o[0] = s[2];
            o[1] = s[1];
            o[2] = s[0];
            o[3] = s[3];
        }
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, None);
        let ii = ICONINFO { fIcon: TRUE, hbmMask: mask, hbmColor: dib.bmp, ..Default::default() };
        let icon = CreateIconIndirect(&ii).unwrap_or_default();
        let _ = DeleteObject(mask.into());
        icon
    }
}

fn run(rx: Receiver<Cmd>) {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        register_class(crate::profile::pw("ShotboatShell"), Some(shell_proc), WNDCLASS_STYLES(0), IDC_ARROW);
        register_class(crate::profile::pw("ShotboatToast"), Some(toast_proc), WNDCLASS_STYLES(0), IDC_HAND);
        register_class(crate::profile::pw("ShotboatPin"), Some(pin_proc), CS_DROPSHADOW | CS_DBLCLKS, IDC_SIZEALL);
        overlay::register();
        crate::scroll::register();
        let h = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            crate::profile::pw("ShotboatShell"),
            w!("Shotboat"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .expect("shell window");
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        let icon = make_icon(32);
        SHELL.with(|s| {
            *s.borrow_mut() = Some(Shell { rx, hotkeys: vec![], busy: false, last_rect: None, taskbar_created, icon });
        });
        add_tray(h, icon);
        MAIN_HWND.store(h.0 as isize, Ordering::SeqCst);
        register_hotkeys(h, true);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        remove_tray(h);
    }
    // safety net: if the UI thread doesn't shut down by itself, end the process
    std::thread::sleep(std::time::Duration::from_millis(2500));
    std::process::exit(0);
}

/// "Shotboat 0.1.1 · built 30 Nov 13:52" (local time of the build).
pub fn version_label() -> String {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
    use windows::Win32::System::Time::FileTimeToSystemTime;
    let secs: u64 = env!("SHOTBOAT_BUILT").parse().unwrap_or(0);
    let ticks = (secs + 11_644_473_600) * 10_000_000;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut local, mut st) = (FILETIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToLocalFileTime(&ft, &mut local);
        let _ = FileTimeToSystemTime(&local, &mut st);
    }
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!(
        "Shotboat {} · built {} {} {:02}:{:02}",
        env!("CARGO_PKG_VERSION"),
        st.wDay,
        M[(st.wMonth.clamp(1, 12) - 1) as usize],
        st.wHour,
        st.wMinute
    )
}

fn tray_data(h: HWND, icon: HICON) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: h,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: icon,
        ..Default::default()
    };
    let tip = wide(&version_label());
    nid.szTip[..tip.len()].copy_from_slice(&tip);
    nid
}

fn add_tray(h: HWND, icon: HICON) {
    unsafe {
        let nid = tray_data(h, icon);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

/// A Windows notification from the tray icon. Clicking it accepts the offered update.
pub fn notify(title: &str, body: &str) {
    let h = MAIN_HWND.load(Ordering::SeqCst);
    if h == 0 {
        return;
    }
    unsafe {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd(h),
            uID: 1,
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_INFO,
            ..Default::default()
        };
        let t: Vec<u16> = title.encode_utf16().take(63).collect();
        nid.szInfoTitle[..t.len()].copy_from_slice(&t);
        let b: Vec<u16> = body.encode_utf16().take(255).collect();
        nid.szInfo[..b.len()].copy_from_slice(&b);
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// Quit this Shotboat (from any thread), as the tray's Quit does.
pub fn quit_self() {
    let h = MAIN_HWND.load(Ordering::SeqCst);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(hwnd(h)), WM_APP_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

fn remove_tray(h: HWND) {
    unsafe {
        let nid = tray_data(h, HICON::default());
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn hotkey_modes(s: &settings::Settings) -> Vec<(String, Mode)> {
    let k = &s.hotkeys;
    vec![
        (k.area.clone(), Mode::Area),
        (k.fullscreen.clone(), Mode::Fullscreen),
        (k.window.clone(), Mode::Window),
        (k.active_window.clone(), Mode::ActiveWindow),
        (k.scrolling.clone(), Mode::Scrolling),
        (k.repeat.clone(), Mode::Repeat),
        (k.ocr.clone(), Mode::Ocr),
        (k.delayed.clone(), Mode::Delayed(0)),
        (k.clipboard.clone(), Mode::Clipboard),
        (k.show.clone(), Mode::Show),
        (k.library.clone(), Mode::Library),
    ]
}

fn register_hotkeys(h: HWND, startup: bool) {
    let s = settings::get();
    let old: Vec<i32> = SHELL.with(|sh| sh.borrow().as_ref().map(|x| x.hotkeys.iter().map(|(i, _)| *i).collect()).unwrap_or_default());
    unsafe {
        for id in old {
            let _ = UnregisterHotKey(Some(h), id);
        }
    }
    let mut ok = vec![];
    let mut failed = vec![];
    for (i, (spec, mode)) in hotkey_modes(&s).into_iter().enumerate() {
        if spec.trim().is_empty() {
            continue;
        }
        let Some((mods, vk)) = settings::parse_hotkey(&spec) else {
            failed.push(format!("{spec} (invalid)"));
            continue;
        };
        let id = i as i32 + 1;
        // a separate (test) profile maps the ids but leaves the real keys to the everyday copy
        let r = if crate::profile::is_default() {
            unsafe { RegisterHotKey(Some(h), id, HOT_KEY_MODIFIERS(mods) | MOD_NOREPEAT, vk) }
        } else {
            Ok(())
        };
        if r.is_ok() {
            ok.push((id, mode));
        } else {
            failed.push(spec);
        }
    }
    SHELL.with(|sh| {
        if let Some(x) = sh.borrow_mut().as_mut() {
            x.hotkeys = ok;
        }
    });
    if !failed.is_empty() {
        show_toast(&format!("Hotkey already in use: {}. Change it in Settings.", failed.join(", ")));
    } else if startup {
        show_toast(&format!("Shotboat is running · {} = area capture", if s.hotkeys.area.is_empty() { "tray icon" } else { &s.hotkeys.area }));
    }
}

const MENU: &[(u32, &str, Option<Mode>)] = &[
    (1, "Capture area", Some(Mode::Area)),
    (2, "Capture fullscreen", Some(Mode::Fullscreen)),
    (3, "Capture window…", Some(Mode::Window)),
    (4, "Scrolling capture", Some(Mode::Scrolling)),
    (5, "Repeat last area", Some(Mode::Repeat)),
    (6, "Copy text from screen (OCR)", Some(Mode::Ocr)),
    (0, "-", None),
    (7, "Delayed capture: 3 s", Some(Mode::Delayed(3))),
    (8, "Delayed capture: 5 s", Some(Mode::Delayed(5))),
    (9, "Delayed capture: 10 s", Some(Mode::Delayed(10))),
    (0, "-", None),
    (10, "Open image from clipboard", Some(Mode::Clipboard)),
    (11, "Open file…", Some(Mode::OpenFile)),
    (12, "Show editor", Some(Mode::Show)),
    (14, "Library…", Some(Mode::Library)),
    (13, "Settings…", Some(Mode::Settings)),
    (21, "Check for updates", None),
    (0, "-", None),
    (99, "Quit Shotboat", None),
];

fn tray_menu(h: HWND) {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let s = settings::get();
        if let Some(r) = crate::update::available() {
            let text = wide(&format!("Update to Shotboat {}…", r.version));
            let _ = AppendMenuW(m, MF_STRING, 20, PCWSTR(text.as_ptr()));
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        }
        let hk = |mode: Mode| -> String {
            let k = &s.hotkeys;
            let v = match mode {
                Mode::Area => &k.area,
                Mode::Fullscreen => &k.fullscreen,
                Mode::Window => &k.window,
                Mode::Scrolling => &k.scrolling,
                Mode::Repeat => &k.repeat,
                Mode::Ocr => &k.ocr,
                Mode::Clipboard => &k.clipboard,
                Mode::Show => &k.show,
                _ => return String::new(),
            };
            if v.is_empty() { String::new() } else { format!("\t{v}") }
        };
        for (id, label, mode) in MENU {
            if *id == 13 && crate::profile::is_default() {
                let text = wide("Start with Windows");
                let flags = if winutil::autostart_enabled() { MF_STRING | MF_CHECKED } else { MF_STRING };
                let _ = AppendMenuW(m, flags, 22, PCWSTR(text.as_ptr()));
            }
            if *label == "-" {
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            } else {
                let text = wide(&format!("{label}{}", mode.map(hk).unwrap_or_default()));
                let _ = AppendMenuW(m, MF_STRING, *id as usize, PCWSTR(text.as_ptr()));
            }
        }
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(h);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, p.x, p.y, Some(0), h, None);
        let _ = PostMessageW(Some(h), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        let cmd = cmd.0 as u32;
        if cmd == 20 {
            crate::update::accept();
            return;
        }
        if cmd == 22 {
            let on = !winutil::autostart_enabled();
            match winutil::toggle_autostart(on) {
                Ok(()) => show_toast(if on { "Shotboat will start when you sign in" } else { "Shotboat won't start when you sign in" }),
                Err(e) => show_toast(&format!("Couldn't change start at sign-in: {e}")),
            }
            return;
        }
        if cmd == 21 {
            crate::update::check_in_background(true);
            return;
        }
        if cmd == 99 {
            send_app(AppMsg::Quit);
            PostQuitMessage(0);
            return;
        }
        if let Some((_, _, Some(mode))) = MENU.iter().find(|(id, _, _)| *id == cmd) {
            // let the menu fade out so it isn't in the screenshot
            std::thread::sleep(std::time::Duration::from_millis(220));
            handle_mode(*mode);
        }
    }
}

unsafe extern "system" fn shell_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_HOTKEY => {
                let id = wp.0 as i32;
                let mode = SHELL.with(|s| s.borrow().as_ref().and_then(|x| x.hotkeys.iter().find(|(i, _)| *i == id).map(|(_, m)| *m)));
                if let Some(m) = mode {
                    handle_mode(m);
                }
                LRESULT(0)
            }
            WM_APP_CMD => {
                loop {
                    let c = SHELL.with(|s| s.borrow().as_ref().and_then(|x| x.rx.try_recv().ok()));
                    let Some(c) = c else { break };
                    match c {
                        Cmd::Capture(m) => handle_mode(m),
                        Cmd::Pin { img, at } => create_pin(img, at),
                        Cmd::Toast(t) => show_toast(&t),
                        Cmd::ReloadHotkeys => register_hotkeys(h, false),
                        Cmd::Quit => PostQuitMessage(0),
                    }
                }
                LRESULT(0)
            }
            WM_COPYDATA => {
                let cds = &*(lp.0 as *const windows::Win32::System::DataExchange::COPYDATASTRUCT);
                if cds.dwData == 0x5753 && !cds.lpData.is_null() {
                    let sl = std::slice::from_raw_parts(cds.lpData as *const u16, cds.cbData as usize / 2);
                    let path = String::from_utf16_lossy(sl).trim_end_matches(char::from(0)).to_string();
                    PENDING_OPEN.with(|p| *p.borrow_mut() = Some(path));
                    SetTimer(Some(h), 77, 10, None);
                }
                LRESULT(1)
            }
            WM_TIMER if wp.0 == 77 => {
                let _ = KillTimer(Some(h), 77);
                if let Some(p) = PENDING_OPEN.with(|p| p.borrow_mut().take()) {
                    open_path(&p);
                }
                LRESULT(0)
            }
            WM_APP_QUIT => {
                send_app(AppMsg::Quit);
                PostQuitMessage(0);
                LRESULT(0)
            }
            WM_TRAY => {
                match lp.0 as u32 {
                    WM_LBUTTONUP | WM_RBUTTONUP | WM_CONTEXTMENU => tray_menu(h),
                    WM_LBUTTONDBLCLK => send_app(AppMsg::Show),
                    NIN_BALLOONUSERCLICK => crate::update::accept(),
                    _ => {}
                }
                LRESULT(0)
            }
            _ => {
                let tc = SHELL.with(|s| s.borrow().as_ref().map(|x| (x.taskbar_created, x.icon)));
                if let Some((tcm, icon)) = tc {
                    if msg == tcm {
                        add_tray(h, icon);
                    }
                }
                DefWindowProcW(h, msg, wp, lp)
            }
        }
    }
}

// ---------------------------------------------------------------- capture dispatch

pub fn handle_mode(mode: Mode) {
    let busy = SHELL.with(|s| s.borrow().as_ref().map(|x| x.busy).unwrap_or(false));
    if busy {
        return;
    }
    SHELL.with(|s| {
        if let Some(x) = s.borrow_mut().as_mut() {
            x.busy = true;
        }
    });
    do_mode(mode);
    SHELL.with(|s| {
        if let Some(x) = s.borrow_mut().as_mut() {
            x.busy = false;
        }
    });
}

fn set_last_rect(r: R) {
    SHELL.with(|s| {
        if let Some(x) = s.borrow_mut().as_mut() {
            x.last_rect = Some(r);
        }
    });
}

fn center(r: R) -> (i32, i32) {
    (r.x + r.w / 2, r.y + r.h / 2)
}

/// Context of the app under the middle of a captured rectangle.
fn ctx_at(r: R, mode: &str) -> Ctx {
    let (x, y) = center(r);
    match context::window_at(x, y) {
        Some(h) => context::from_hwnd(h, mode),
        None => Ctx { app: "Desktop".into(), mode: mode.into(), ..Default::default() },
    }
}

fn do_mode(mode: Mode) {
    crate::log(&format!("mode {mode:?}"));
    match mode {
        Mode::Area => match overlay::select(Purpose::Capture) {
            Some(Sel::Area(img, r)) => {
                set_last_rect(r);
                let ctx = ctx_at(r, "area");
                deliver(img, Some(r), Some(ctx));
            }
            Some(Sel::Window(img, r, h)) => deliver(img, Some(r), Some(context::from_hwnd(h, "window"))),
            None => {}
        },
        Mode::Window => match overlay::select(Purpose::Window) {
            Some(Sel::Area(img, r)) => {
                let ctx = ctx_at(r, "area");
                deliver(img, Some(r), Some(ctx));
            }
            Some(Sel::Window(img, r, h)) => deliver(img, Some(r), Some(context::from_hwnd(h, "window"))),
            None => {}
        },
        Mode::Fullscreen => {
            let (x, y) = winutil::cursor_pos();
            let (mon, _) = winutil::monitor_at(x, y);
            // decide the app before anything of ours appears on screen
            let ctx = context::foreground_on(mon, "fullscreen");
            match winutil::capture_rect(mon) {
                Ok(img) => deliver(img, Some(mon), Some(ctx)),
                Err(e) => show_toast(&format!("Capture failed: {e}")),
            }
        }
        Mode::ActiveWindow => {
            let fg = winutil::foreground_window();
            let ours = fg == EDITOR_HWND.load(Ordering::SeqCst) || fg == 0;
            let ctx = (!ours).then(|| context::from_hwnd(fg, "window"));
            let got = if ours { None } else { winutil::capture_window(fg) };
            match got {
                Some((img, r)) => deliver(img, Some(r), ctx),
                None => {
                    if let Some(r) = (!ours).then(|| winutil::window_bounds(hwnd(fg))).flatten() {
                        if let Ok(img) = winutil::capture_rect(r) {
                            deliver(img, Some(r), ctx);
                            return;
                        }
                    }
                    do_mode(Mode::Window)
                }
            }
        }
        Mode::Repeat => {
            let last = SHELL.with(|s| s.borrow().as_ref().and_then(|x| x.last_rect));
            match last {
                Some(r) => {
                    let ctx = ctx_at(r, "area");
                    match winutil::capture_rect(r) {
                        Ok(img) => deliver(img, Some(r), Some(ctx)),
                        Err(e) => show_toast(&format!("Capture failed: {e}")),
                    }
                }
                None => do_mode(Mode::Area),
            }
        }
        Mode::Scrolling => {
            if let Some(Sel::Area(_, r) | Sel::Window(_, r, _)) = overlay::select(Purpose::Scroll) {
                let ctx = ctx_at(r, "scrolling");
                if let Some(img) = crate::scroll::run(r) {
                    deliver(img, Some(r), Some(ctx));
                }
            }
        }
        Mode::Ocr => {
            if let Some(Sel::Area(img, _) | Sel::Window(img, _, _)) = overlay::select(Purpose::Ocr) {
                show_toast("Recognizing text…");
                std::thread::spawn(move || {
                    let msg = ocr_to_clipboard(&img);
                    toast(msg);
                });
            }
        }
        Mode::Delayed(n) => {
            let n = if n == 0 { settings::get().delay_seconds.max(1) } else { n };
            show_toast(&format!("Capturing fullscreen in {n} s…"));
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(n as u64));
                send(Cmd::Capture(Mode::Fullscreen));
            });
        }
        Mode::Clipboard => match winutil::clipboard_get_image() {
            Some(img) => open_editor(img, None, None),
            None => show_toast("No image in the clipboard"),
        },
        Mode::Show => send_app(AppMsg::Show),
        Mode::OpenFile => send_app(AppMsg::OpenFile),
        Mode::Settings => send_app(AppMsg::ShowSettings),
        Mode::Library => send_app(AppMsg::ShowLibrary),
    }
}

/// OCR + QR on an image, put the text on the clipboard; returns a toast message.
pub fn ocr_to_clipboard(img: &RgbaImage) -> String {
    let s = settings::get();
    let qr = winutil::decode_qr(img);
    let text = match winutil::ocr(img, s.ocr_keep_linebreaks) {
        Ok(t) => t,
        Err(e) if qr.is_empty() => return format!("{e}"),
        Err(_) => String::new(),
    };
    let mut parts = qr.clone();
    if !text.is_empty() && qr.is_empty() {
        parts.push(text.clone());
    }
    let all = parts.join("\n");
    if all.trim().is_empty() {
        return "No text found".into();
    }
    let _ = winutil::clipboard_set_text(&all);
    let preview: String = all.chars().take(120).collect();
    if !qr.is_empty() { format!("QR code copied: {preview}") } else { format!("Text copied: {preview}") }
}

fn deliver(img: RgbaImage, at: Option<R>, ctx: Option<Ctx>) {
    let s = settings::get();
    let mut msgs = vec![];
    if s.auto_copy && winutil::clipboard_set_image(&img).is_ok() {
        msgs.push("Copied".to_string());
    }
    // the library files every capture under its app; without it, the old "auto-save" applies
    let capture_id = match ctx {
        Some(ctx) if s.library => Some(library::submit(img.clone(), ctx)),
        _ => {
            if s.auto_save {
                match winutil::save_to_folder(&img) {
                    Ok(p) => msgs.push(format!("Saved {}", p.file_name().unwrap_or_default().to_string_lossy())),
                    Err(e) => msgs.push(format!("Save failed: {e}")),
                }
            }
            None
        }
    };
    if !msgs.is_empty() {
        show_toast(&msgs.join(" · "));
    }
    if s.open_editor || (!s.auto_copy && !s.auto_save && capture_id.is_none()) {
        open_editor(img, at, capture_id);
    } else if capture_id.is_some() && !s.auto_copy {
        show_toast("Saved to your Shotboat library");
    }
}

/// Size and place the editor window on the capture's monitor, then show it.
fn send_app_open_file(img: RgbaImage, path: &str) {
    open_editor_with(img, None, None, Some(path.into()));
}

pub fn open_editor(img: RgbaImage, at: Option<R>, capture_id: Option<String>) {
    open_editor_with(img, at, capture_id, None);
}

pub fn open_editor_with(img: RgbaImage, at: Option<R>, capture_id: Option<String>, file: Option<std::path::PathBuf>) {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let origin = at.map(|r| (r.x, r.y));
    send_app(AppMsg::Open { img, origin, capture_id, file });
    let eh = EDITOR_HWND.load(Ordering::SeqCst);
    crate::log(&format!("open_editor {w}x{h} hwnd={eh}"));
    if eh == 0 {
        return;
    }
    let (cx, cy) = match at {
        Some(r) => (r.x + r.w / 2, r.y + r.h / 2),
        None => winutil::cursor_pos(),
    };
    let (_, work) = winutil::monitor_at(cx, cy);
    let scale = winutil::dpi_scale_at(cx, cy);
    let ww = ((w as f32 + 60.0 * scale) as i32).clamp((860.0 * scale) as i32, (work.w as f32 * 0.94) as i32);
    let wh = ((h as f32 + 170.0 * scale) as i32).clamp((560.0 * scale) as i32, (work.h as f32 * 0.94) as i32);
    let x = work.x + (work.w - ww) / 2;
    let y = work.y + (work.h - wh) / 2;
    show_editor_window(eh, Some((x, y, ww, wh)));
}

pub fn show_editor_window(eh: isize, place: Option<(i32, i32, i32, i32)>) {
    unsafe {
        let h = hwnd(eh);
        let mut place = place;
        let mut wr = RECT::default();
        let _ = GetWindowRect(h, &mut wr);
        if place.is_none() && wr.left < -10000 {
            // first show: the window starts off-screen to hide eframe's startup frame
            let (cx, cy) = winutil::cursor_pos();
            let (_, work) = winutil::monitor_at(cx, cy);
            let scale = winutil::dpi_scale_at(cx, cy);
            let ww = ((1100.0 * scale) as i32).min(work.w * 9 / 10);
            let wh = ((720.0 * scale) as i32).min(work.h * 9 / 10);
            place = Some((work.x + (work.w - ww) / 2, work.y + (work.h - wh) / 2, ww, wh));
        }
        if let Some((x, y, ww, wh)) = place {
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetWindowPos(h, None, x, y, ww, wh, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        let _ = ShowWindow(h, if IsIconic(h).as_bool() { SW_RESTORE } else { SW_SHOW });
        // Allow focus steal: we were just activated by a hotkey/overlay.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
                let _ = SetForegroundWindow(h);
    }
}

// ---------------------------------------------------------------- toast

thread_local! {
    static TOAST: RefCell<(isize, String)> = const { RefCell::new((0, String::new())) };
}

fn ui_font(px: f32) -> HFONT {
    unsafe {
        CreateFontW(
            -(px as i32),
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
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

pub fn show_toast(text: &str) {
    if !settings::get().toasts {
        return;
    }
    let text: String = text.chars().take(160).collect::<String>().replace('\n', " ⏎ ");
    unsafe {
        let mut th = TOAST.with(|t| t.borrow().0);
        if th == 0 {
            let h = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                crate::profile::pw("ShotboatToast"),
                w!(""),
                WS_POPUP,
                0,
                0,
                10,
                10,
                None,
                None,
                None,
                None,
            );
            let Ok(h) = h else { return };
            let _ = SetLayeredWindowAttributes(h, COLORREF(0), 238, LWA_ALPHA);
            // a toast must never end up inside a screenshot
            crate::scroll::exclude_from_capture(h);
            th = h.0 as isize;
        }
        TOAST.with(|t| *t.borrow_mut() = (th, text.clone()));
        let h = hwnd(th);
        let (cx, cy) = winutil::cursor_pos();
        let (_, work) = winutil::monitor_at(cx, cy);
        let scale = winutil::dpi_scale_at(cx, cy);
        let font = ui_font(15.0 * scale);
        let dc = GetDC(Some(h));
        let old = SelectObject(dc, font.into());
        let wt = wide(&text);
        let mut sz = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, &wt[..wt.len() - 1], &mut sz);
        SelectObject(dc, old);
        ReleaseDC(Some(h), dc);
        let _ = DeleteObject(font.into());
        let pad_x = (22.0 * scale) as i32;
        let pad_y = (12.0 * scale) as i32;
        let tw = (sz.cx + pad_x * 2).min(work.w - 40);
        let thh = sz.cy + pad_y * 2;
        let x = work.x + (work.w - tw) / 2;
        let y = work.y + work.h - thh - (48.0 * scale) as i32;
        let rgn = CreateRoundRectRgn(0, 0, tw + 1, thh + 1, thh / 2 * 2, thh / 2 * 2);
        SetWindowRgn(h, Some(rgn), true);
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, tw, thh, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let _ = InvalidateRect(Some(h), None, true);
        SetTimer(Some(h), 1, 2400, None);
    }
}

unsafe extern "system" fn toast_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(h, &mut rc);
                let br = CreateSolidBrush(COLORREF(0x00302A28));
                FillRect(dc, &rc, br);
                let _ = DeleteObject(br.into());
                let (cx, cy) = winutil::cursor_pos();
                let font = ui_font(15.0 * winutil::dpi_scale_at(cx, cy));
                let old = SelectObject(dc, font.into());
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, COLORREF(0x00FFFFFF));
                let mut t = wide(&TOAST.with(|t| t.borrow().1.clone()));
                t.pop();
                DrawTextW(dc, &mut t, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                SelectObject(dc, old);
                let _ = DeleteObject(font.into());
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            WM_TIMER | WM_LBUTTONDOWN => {
                let _ = KillTimer(Some(h), 1);
                let _ = ShowWindow(h, SW_HIDE);
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}

// ---------------------------------------------------------------- pins

struct Pin {
    img: RgbaImage,
    dib: Dib,
    scale: f32,
    alpha: u8,
}

fn create_pin(img: RgbaImage, at: Option<(i32, i32)>) {
    let Ok(dib) = Dib::from_image(&img) else { return };
    let (cx, cy) = winutil::cursor_pos();
    let (_, work) = winutil::monitor_at(at.map(|a| a.0).unwrap_or(cx), at.map(|a| a.1).unwrap_or(cy));
    let fit = ((work.w as f32 * 0.8) / img.width() as f32).min((work.h as f32 * 0.8) / img.height() as f32).min(1.0);
    let (w, h) = ((img.width() as f32 * fit) as i32, (img.height() as f32 * fit) as i32);
    let (x, y) = at.unwrap_or((cx - w / 2, cy - h / 2));
    let pin = Box::new(Pin { img, dib, scale: fit, alpha: 255 });
    unsafe {
        let Ok(hw) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            crate::profile::pw("ShotboatPin"),
            w!("Pinned screenshot"),
            WS_POPUP,
            x,
            y,
            w,
            h,
            None,
            None,
            None,
            None,
        ) else {
            return;
        };
        let _ = SetLayeredWindowAttributes(hw, COLORREF(0), 255, LWA_ALPHA);
        SetWindowLongPtrW(hw, GWLP_USERDATA, Box::into_raw(pin) as isize);
        let _ = ShowWindow(hw, SW_SHOW);
        let _ = SetForegroundWindow(hw);
    }
}

unsafe fn pin_of<'a>(h: HWND) -> Option<&'a mut Pin> {
    unsafe {
        let p = GetWindowLongPtrW(h, GWLP_USERDATA) as *mut Pin;
        p.as_mut()
    }
}

fn pin_resize(h: HWND, pin: &mut Pin, new_scale: f32, anchor: Option<POINT>) {
    let new_scale = new_scale.clamp(0.05, 8.0);
    unsafe {
        let mut rc = RECT::default();
        let _ = GetWindowRect(h, &mut rc);
        let (ow, oh) = ((rc.right - rc.left) as f32, (rc.bottom - rc.top) as f32);
        let nw = (pin.img.width() as f32 * new_scale).max(16.0);
        let nh = (pin.img.height() as f32 * new_scale).max(16.0);
        let a = anchor.unwrap_or(POINT { x: rc.left + ow as i32 / 2, y: rc.top + oh as i32 / 2 });
        let fx = (a.x - rc.left) as f32 / ow;
        let fy = (a.y - rc.top) as f32 / oh;
        let nx = a.x - (fx * nw) as i32;
        let ny = a.y - (fy * nh) as i32;
        pin.scale = new_scale;
        let _ = SetWindowPos(h, None, nx, ny, nw as i32, nh as i32, SWP_NOZORDER | SWP_NOACTIVATE);
        let _ = InvalidateRect(Some(h), None, false);
    }
}

fn pin_alpha(h: HWND, pin: &mut Pin, a: u8) {
    pin.alpha = a.max(20);
    unsafe {
        let _ = SetLayeredWindowAttributes(h, COLORREF(0), pin.alpha, LWA_ALPHA);
    }
}

fn pin_menu(h: HWND, pin: &mut Pin) {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let items: &[(usize, &str)] = &[
            (1, "Copy\tCtrl+C"),
            (2, "Save\tCtrl+S"),
            (3, "Open in editor\tE"),
            (0, "-"),
            (4, "Opacity 100%\t0"),
            (5, "Opacity 75%"),
            (6, "Opacity 50%\t5"),
            (7, "Opacity 25%"),
            (8, "Original size\t1:1"),
            (0, "-"),
            (9, "Close\tEsc"),
        ];
        for (id, label) in items {
            if *label == "-" {
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            } else {
                let t = wide(label);
                let _ = AppendMenuW(m, MF_STRING, *id, PCWSTR(t.as_ptr()));
            }
        }
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, Some(0), h, None).0;
        let _ = DestroyMenu(m);
        pin_command(h, pin, cmd as u32);
    }
}

fn pin_command(h: HWND, pin: &mut Pin, cmd: u32) {
    match cmd {
        1 => {
            if winutil::clipboard_set_image(&pin.img).is_ok() {
                show_toast("Copied");
            }
        }
        2 => match winutil::save_to_folder(&pin.img) {
            Ok(p) => show_toast(&format!("Saved {}", p.display())),
            Err(e) => show_toast(&format!("Save failed: {e}")),
        },
        3 => {
            let img = pin.img.clone();
            unsafe {
                let _ = DestroyWindow(h);
            }
            open_editor(img, None, None);
        }
        4 => pin_alpha(h, pin, 255),
        5 => pin_alpha(h, pin, 191),
        6 => pin_alpha(h, pin, 128),
        7 => pin_alpha(h, pin, 64),
        8 => pin_resize(h, pin, 1.0, None),
        9 => unsafe {
            let _ = DestroyWindow(h);
        },
        _ => {}
    }
}

unsafe extern "system" fn pin_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let Some(pin) = pin_of(h) else { return DefWindowProcW(h, msg, wp, lp) };
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(h, &mut rc);
                SetStretchBltMode(dc, if pin.scale < 1.0 { HALFTONE } else { COLORONCOLOR });
                let _ = StretchBlt(dc, 0, 0, rc.right, rc.bottom, Some(pin.dib.dc), 0, 0, pin.dib.w, pin.dib.h, SRCCOPY);
                let br = CreateSolidBrush(COLORREF(0x00909090));
                let _ = FrameRect(dc, &rc, br);
                let _ = DeleteObject(br.into());
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let _ = ReleaseCapture();
                SendMessageW(h, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(0)));
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                let _ = DestroyWindow(h);
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                pin_menu(h, pin);
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) as i16) as f32 / 120.0;
                let ctrl = (wp.0 & 0x0008) != 0; // MK_CONTROL
                if ctrl {
                    let a = (pin.alpha as f32 + delta * 20.0).clamp(20.0, 255.0) as u8;
                    pin_alpha(h, pin, a);
                } else {
                    let p = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
                    pin_resize(h, pin, pin.scale * 1.1f32.powf(delta), Some(p));
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                let vk = wp.0 as u32;
                match vk {
                    0x1B | 0x2E => {
                        let _ = DestroyWindow(h);
                    }
                    0x43 if ctrl => pin_command(h, pin, 1),
                    0x53 if ctrl => pin_command(h, pin, 2),
                    0x45 => pin_command(h, pin, 3),
                    0x30 => pin_alpha(h, pin, 255),
                    0x31..=0x39 => pin_alpha(h, pin, ((vk - 0x30) as f32 / 10.0 * 255.0) as u8),
                    0xBB | 0x6B => pin_resize(h, pin, pin.scale * 1.1, None),
                    0xBD | 0x6D => pin_resize(h, pin, pin.scale / 1.1, None),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_NCDESTROY => {
                let p = GetWindowLongPtrW(h, GWLP_USERDATA) as *mut Pin;
                SetWindowLongPtrW(h, GWLP_USERDATA, 0);
                if !p.is_null() {
                    drop(Box::from_raw(p));
                }
                DefWindowProcW(h, msg, wp, lp)
            }
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}
