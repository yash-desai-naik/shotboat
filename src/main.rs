#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod context;
mod editor;
mod library;
mod measure;
mod ocr_engine;
mod profile;
mod overlay;
mod render;
mod scroll;
mod settings;
mod shell;
mod stitch;
mod update;
mod winutil;

use eframe::egui;
use image::RgbaImage;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, OnceLock};

pub enum AppMsg {
    Open { img: RgbaImage, origin: Option<(i32, i32)>, capture_id: Option<String>, file: Option<std::path::PathBuf> },
    /// a capture has been filed in the library at `path`
    Archived { id: String, path: std::path::PathBuf },
    /// the library index changed (OCR finished, entry edited)
    LibraryChanged,
    ShowLibrary,
    Show,
    ShowSettings,
    OpenFile,
    Quit,
}

static APP_TX: OnceLock<Mutex<Sender<AppMsg>>> = OnceLock::new();
static APP_RX: Mutex<Option<Receiver<AppMsg>>> = Mutex::new(None);
pub static EGUI_CTX: OnceLock<egui::Context> = OnceLock::new();

pub fn send_app(m: AppMsg) {
    if let Some(tx) = APP_TX.get() {
        let _ = tx.lock().unwrap().send(m);
    }
    if let Some(c) = EGUI_CTX.get() {
        c.request_repaint();
    }
}

/// Append a line to %TEMP%\Shotboat\shotboat.log (diagnostics).
pub fn log(msg: &str) {
    use std::io::Write;
    let dir = std::env::temp_dir().join(crate::profile::name("Shotboat"));
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("shotboat.log")) {
        let t = winutil::local_time();
        let _ = writeln!(f, "{:02}:{:02}:{:02}.{:03} {msg}", t.3, t.4, t.5, t.6);
    }
}

pub fn app_rx() -> Receiver<AppMsg> {
    APP_RX.lock().unwrap().take().expect("app receiver taken twice")
}

fn attach_console() {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

/// Command-line helpers (also used to verify features without the GUI).
fn cli(args: &[String]) -> Option<i32> {
    let a = args.get(1)?.as_str();
    attach_console();
    let out = |r: anyhow::Result<()>| match r {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    };
    Some(match a {
        "--capture-full" => out((|| {
            let (img, v) = winutil::capture_virtual()?;
            let p = args.get(2).ok_or_else(|| anyhow::anyhow!("missing output path"))?;
            winutil::save_image(&img, std::path::Path::new(p), 90)?;
            println!("captured virtual screen {}x{} at ({}, {}) -> {p}", v.w, v.h, v.x, v.y);
            Ok(())
        })()),
        "--capture-window" => out((|| {
            let wins = winutil::list_windows(std::process::id());
            let (h, r) = wins.first().ok_or_else(|| anyhow::anyhow!("no windows"))?;
            let (img, f) = winutil::capture_window(*h).ok_or_else(|| anyhow::anyhow!("PrintWindow failed for {:?}", r))?;
            let p = args.get(2).ok_or_else(|| anyhow::anyhow!("missing output path"))?;
            winutil::save_image(&img, std::path::Path::new(p), 90)?;
            println!("window '{}' {}x{} at ({}, {}) -> {p}", winutil::window_title(winutil::hwnd(*h)), f.w, f.h, f.x, f.y);
            Ok(())
        })()),
        "--ocr" => out((|| {
            let img = image::open(args.get(2).ok_or_else(|| anyhow::anyhow!("missing image path"))?)?.to_rgba8();
            println!("{}", winutil::ocr(&img, true)?);
            Ok(())
        })()),
        "--qr" => out((|| {
            let img = image::open(args.get(2).ok_or_else(|| anyhow::anyhow!("missing image path"))?)?.to_rgba8();
            println!("{:?}", winutil::decode_qr(&img));
            Ok(())
        })()),
        "--clipboard-roundtrip" => out((|| {
            let img = RgbaImage::from_fn(64, 32, |x, y| image::Rgba([x as u8 * 4, y as u8 * 8, 77, 255]));
            winutil::clipboard_set_image(&img)?;
            let back = winutil::clipboard_get_image().ok_or_else(|| anyhow::anyhow!("no image read back"))?;
            anyhow::ensure!(back.as_raw() == img.as_raw(), "clipboard image differs");
            println!("clipboard image round-trip OK ({}x{})", back.width(), back.height());
            Ok(())
        })()),
        "--render-demo" => out((|| {
            use eframe::egui::{Color32, pos2};
            use render::{Ann, Kind};
            let src = args.get(2).ok_or_else(|| anyhow::anyhow!("usage: --render-demo <in> <out>"))?;
            let base = image::open(src)?.to_rgba8();
            let (w, h) = (base.width() as f32, base.height() as f32);
            let p = |x: f32, y: f32| pos2(w * x, h * y);
            let mk = |k: Kind, a, b| {
                let mut x = Ann::new(k, a);
                x.b = b;
                x
            };
            let mut anns = vec![];
            let mut r = mk(Kind::Rect, p(0.05, 0.1), p(0.3, 0.35));
            r.width = 5.0;
            anns.push(r);
            let mut o = mk(Kind::Oval, p(0.35, 0.1), p(0.5, 0.35));
            o.color = Color32::from_rgb(0, 122, 255);
            anns.push(o);
            anns.push(mk(Kind::Arrow, p(0.6, 0.5), p(0.45, 0.4)));
            let mut a2 = mk(Kind::Arrow, p(0.55, 0.1), p(0.7, 0.2));
            a2.style = 2;
            anns.push(a2);
            anns.push(mk(Kind::Line, p(0.75, 0.1), p(0.95, 0.15)));
            let mut m = mk(Kind::Marker, p(0.05, 0.45), p(0.3, 0.45));
            m.color = Color32::from_rgb(255, 214, 10);
            m.width = 22.0;
            anns.push(m);
            let mut pen = Ann::new(Kind::Pen, p(0.05, 0.6));
            pen.points = (0..40).map(|i| p(0.05 + i as f32 * 0.005, 0.6 + (i as f32 * 0.4).sin() * 0.04)).collect();
            anns.push(pen);
            for (i, s) in [0u8, 1, 2].iter().enumerate() {
                let mut t = Ann::new(Kind::Text, p(0.3 + i as f32 * 0.15, 0.55));
                t.text = format!("Text {i}");
                t.size = 28.0;
                t.style = *s;
                anns.push(t);
            }
            for (i, n) in ["1", "2", "12"].iter().enumerate() {
                let mut c = Ann::new(Kind::Counter, p(0.8 + i as f32 * 0.05, 0.3));
                c.text = n.to_string();
                c.size = 16.0;
                anns.push(c);
            }
            let mut b = mk(Kind::Blur, p(0.05, 0.75), p(0.2, 0.95));
            b.size = 10.0;
            anns.push(b);
            let mut px = mk(Kind::Pixelate, p(0.22, 0.75), p(0.37, 0.95));
            px.size = 10.0;
            anns.push(px);
            anns.push(mk(Kind::Erase, p(0.39, 0.75), p(0.54, 0.95)));
            let mut mg = mk(Kind::Magnifier, p(0.6, 0.75), p(0.65, 0.85));
            mg.c = p(0.75, 0.8);
            mg.size = 2.5;
            anns.push(mg);
            let mut ru = mk(Kind::Ruler, p(0.85, 0.6), p(0.98, 0.6));
            ru.width = 2.0;
            anns.push(ru);
            let mut sp = mk(Kind::Spotlight, p(0.03, 0.05), p(0.55, 0.4));
            sp.opacity = 0.45;
            anns.push(sp);
            let img = render::render(&base, &anns, &[]);
            let bd = render::Backdrop { on: true, preset: 3, padding: 60.0, radius: 14.0, shadow: 30.0 };
            let img = render::apply_backdrop(&img, &bd);
            let o = args.get(3).ok_or_else(|| anyhow::anyhow!("missing output"))?;
            winutil::save_image(&img, std::path::Path::new(o), 90)?;
            println!("rendered {} annotations -> {o}", anns.len());
            Ok(())
        })()),
        "--export-icon" => out((|| {
            let p = args.get(2).ok_or_else(|| anyhow::anyhow!("missing output path"))?;
            winutil::export_icon(std::path::Path::new(p))?;
            let png = std::path::Path::new(p).with_extension("png");
            let img = RgbaImage::from_raw(256, 256, winutil::app_icon_rgba(256)).unwrap();
            winutil::save_image(&img, &png, 90)?;
            println!("icon -> {p} and {}", png.display());
            Ok(())
        })()),
        "--search" => {
            let q = args.get(2).cloned().unwrap_or_default();
            let all = library::load();
            let hits = library::search(&all, &q, None);
            println!("{} of {} screenshots match {:?}", hits.len(), all.len(), q);
            for e in hits.iter().take(20) {
                println!("{}  [{}]  {}  ->  {}", e.time, e.app, e.context, e.path);
                if let Some(s) = library::snippet(e, &q) {
                    println!("      {s}");
                }
            }
            0
        }
        "--headline" => out((|| {
            let img = image::open(args.get(2).ok_or_else(|| anyhow::anyhow!("missing image path"))?)?.to_rgba8();
            let lines = winutil::ocr_lines(&img)?;
            println!("{} lines; headline: {:?}", lines.len(), context::headline(&lines, img.height() as f32));
            let mut by_h = lines.clone();
            by_h.sort_by(|a, b| b.height.partial_cmp(&a.height).unwrap());
            for l in by_h.iter().take(5) {
                println!("  h={:.1} y={:.0} {}", l.height, l.y, l.text.chars().take(60).collect::<String>());
            }
            Ok(())
        })()),
        "--library-selftest" => out((|| {
            use eframe::egui::{Color32, pos2};
            use std::time::{Duration, Instant};
            let make = |word: &str| {
                let base = RgbaImage::from_pixel(900, 220, image::Rgba([255, 255, 255, 255]));
                let mut a = render::Ann::new(render::Kind::Text, pos2(30.0, 60.0));
                a.text = format!("Quarterly {word} report");
                a.size = 56.0;
                a.color = Color32::BLACK;
                render::render(&base, &[a], &[])
            };
            let wait = |what: &str, f: &dyn Fn() -> bool| -> anyhow::Result<()> {
                let t = Instant::now();
                while !f() {
                    anyhow::ensure!(t.elapsed() < Duration::from_secs(60), "timed out waiting for {what}");
                    std::thread::sleep(Duration::from_millis(200));
                }
                Ok(())
            };
            let ctx = context::Ctx { app: "Selftest App".into(), exe: "selftest.exe".into(), title: "Budget sheet - Selftest App".into(), mode: "area".into() };
            let id = library::submit(make("ALPHA"), ctx);
            let path = library::wait_path(&id, Duration::from_secs(30)).ok_or_else(|| anyhow::anyhow!("not filed"))?;
            println!("filed: {}", path.display());
            anyhow::ensure!(path.exists(), "file missing");
            wait("first OCR", &|| library::find(&id).is_some_and(|e| e.ocr_done))?;
            let e = library::find(&id).unwrap();
            println!("ocr 1: {:?}", e.text);
            anyhow::ensure!(e.text.to_lowercase().contains("alpha"), "OCR didn't read ALPHA");
            // "Ctrl+S": save an edited version over the same file, then reindex
            let edited = make("BRAVO");
            winutil::save_image(&edited, &path, 90)?;
            library::reindex(&id, edited);
            wait("reindex", &|| library::find(&id).is_some_and(|e| e.text.to_lowercase().contains("bravo")))?;
            let all = library::load();
            anyhow::ensure!(all.iter().filter(|e| e.id == id).count() == 1, "duplicate entries");
            let files = std::fs::read_dir(path.parent().unwrap())?.count();
            anyhow::ensure!(files == 1, "expected one file in the app folder, found {files}");
            anyhow::ensure!(library::search(&all, "bravo", None).iter().any(|e| e.id == id), "search for new text failed");
            anyhow::ensure!(!library::search(&all, "alpha", None).iter().any(|e| e.id == id), "old text still indexed");
            println!("save-over + reindex: ok (one file, one entry, new text searchable, old text gone)");
            library::delete(&id)?;
            anyhow::ensure!(!path.exists(), "file still there after delete");
            anyhow::ensure!(library::find(&id).is_none(), "entry still listed after delete");
            println!("delete: ok ({} moved to the Recycle Bin)", path.file_name().unwrap().to_string_lossy());
            Ok(())
        })()),
        "--rescan" => {
            library::scan_now();
            println!("library now has {} screenshots", library::load().len());
            0
        }
        "--stitch-dir" => out((|| {
            let dir = std::path::PathBuf::from(args.get(2).ok_or_else(|| anyhow::anyhow!("missing folder"))?);
            let mut files: Vec<_> = std::fs::read_dir(&dir)?.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("frame"))).collect();
            files.sort();
            let first = image::open(dir.join("first.png"))?.to_rgba8();
            let mut prev = first.clone();
            let mut st = stitch::Stitcher::new(first, 50_000);
            for f in &files {
                let img = image::open(f)?.to_rgba8();
                println!("{}: {}", f.file_name().unwrap().to_string_lossy(), stitch::diagnose(&prev, &img));
                let r = st.push(img.clone());
                println!("    -> {r:?}");
                prev = img;
            }
            let out = st.finish();
            if let Some(o) = args.get(3) {
                out.save(o)?;
            }
            println!("result {}x{}", out.width(), out.height());
            Ok(())
        })()),
        "--check-capture-exclusion" => out((|| {
            use windows::Win32::Foundation::*;
            use windows::Win32::Graphics::Gdi::*;
            use windows::Win32::UI::WindowsAndMessaging::*;
            unsafe {
                unsafe extern "system" fn wp(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
                    unsafe { DefWindowProcW(h, m, w, l) }
                }
                let class = windows::core::w!("ShotboatCaptureCheck");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(wp),
                    hInstance: windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?.into(),
                    lpszClassName: class,
                    hbrBackground: CreateSolidBrush(COLORREF(0x00FF00FF)),
                    ..Default::default()
                };
                RegisterClassW(&wc);
                let (cx, cy) = winutil::cursor_pos();
                let (mon, _) = winutil::monitor_at(cx, cy);
                let (x, y) = (mon.x + 40, mon.y + 40);
                let h = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class, None, WS_POPUP, x, y, 120, 60, None, None, None, None)?;
                let check = |label: &str| -> anyhow::Result<usize> {
                    let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                    let _ = InvalidateRect(Some(h), None, true);
                    let _ = UpdateWindow(h);
                    let mut msg = MSG::default();
                    for _ in 0..30 {
                        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    let img = winutil::capture_rect(winutil::R { x: x + 10, y: y + 10, w: 100, h: 40 })?;
                    let magenta = img.pixels().filter(|p| p.0[0] > 230 && p.0[1] < 30 && p.0[2] > 230).count();
                    println!("{label}: {magenta} of {} pixels are the test window's magenta", img.pixels().count());
                    Ok(magenta)
                };
                let before = check("normal window")?;
                scroll::exclude_from_capture(h);
                let after = check("excluded window")?;
                let _ = DestroyWindow(h);
                anyhow::ensure!(before > 3000, "the test window didn't show up in the normal grab, test inconclusive");
                anyhow::ensure!(after == 0, "excluded window still captured");
                println!("ok: excluded windows don't appear in screen grabs");
            }
            Ok(())
        })()),
        "--ocr-compare" => out((|| {
            let img = image::open(args.get(2).ok_or_else(|| anyhow::anyhow!("missing image path"))?)?.to_rgba8();
            for (name, lines) in [("built-in", winutil::ocr_lines(&img)), ("windows", winutil::ocr_lines_windows(&img))] {
                println!("--- {name}");
                for l in lines? {
                    println!("  {}", l.text);
                }
            }
            Ok(())
        })()),
        "--quit" => {
            println!("{}", if shell::quit_existing_instance() { "asked Shotboat to quit" } else { "Shotboat is not running" });
            0
        }
        "--list-windows" => {
            for (h, r) in winutil::list_windows(std::process::id()).iter().take(15) {
                println!("{:>8} {:?} {}", h, r, winutil::window_title(winutil::hwnd(*h)));
            }
            0
        }
        "--apply-update" => {
            let (Some(setup), Some(pid), Some(dir)) = (args.get(2), args.get(3).and_then(|p| p.parse().ok()), args.get(4)) else {
                eprintln!("usage: --apply-update <setup.exe> <pid> <install dir>");
                return Some(2);
            };
            update::apply_update(std::path::Path::new(setup), pid, std::path::Path::new(dir))
        }
        "--check-update" => out((|| {
            match update::check()? {
                Some(r) => println!(
                    "Shotboat {} is available (this is {}): {}
  installer: {}
  checksums: {}",
                    r.version,
                    update::current_version(),
                    r.page,
                    r.setup_url.as_deref().unwrap_or("(missing)"),
                    r.sums_url.as_deref().unwrap_or("(missing)")
                ),
                None => println!("Shotboat {} is up to date", update::current_version()),
            }
            Ok(())
        })()),
        "--version" => {
            println!("{}", shell::version_label());
            0
        }
        "--help" | "-h" => {
            println!("Shotboat — run without arguments to start in the tray. Also: shotboat <image> opens it.
  --search \"words app:name\"   search the library
  --check-update               ask GitHub whether a newer Shotboat exists
  --quit
  --capture-full <out.png>
  --capture-window <out.png>
  --ocr <image>
  --headline <image>
  --qr <image>
  --clipboard-roundtrip
  --list-windows
  --render-demo <in.png> <out.png>
  --export-icon <out.ico>");
            0
        }
        _ => return None,
    })
}

fn main() {
    unsafe {
        use windows::Win32::UI::HiDpi::*;
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let args: Vec<String> = std::env::args().collect();
    if let Some(code) = cli(&args) {
        std::process::exit(code);
    }

    let startup_file = args.get(1).filter(|a| std::path::Path::new(a).is_file()).cloned();

    // single instance
    unsafe {
        use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
        use windows::Win32::System::Threading::CreateMutexW;
        let _m = CreateMutexW(None, true, crate::profile::pw("Shotboat.SingleInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            shell::signal_existing_instance(startup_file.as_deref());
            return;
        }
        std::mem::forget(_m);
    }

    let (tx, rx) = channel();
    APP_TX.set(Mutex::new(tx)).ok();
    *APP_RX.lock().unwrap() = Some(rx);
    log(&shell::version_label());
    shell::spawn();
    if settings::get().library {
        library::rescan();
    }
    update::start_schedule();
    // The registry is the truth for start-at-sign-in: the installer or an older copy may have set it.
    if profile::is_default() {
        let on = winutil::autostart_enabled();
        let mut s = settings::get();
        if s.autostart != on {
            s.autostart = on;
            settings::set(s);
        }
    }
    if let Some(f) = &startup_file {
        // opened via "Open with" / command line: the shell thread loads it and shows the editor
        let f = f.clone();
        std::thread::spawn(move || {
            while shell::EDITOR_HWND.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
            shell::signal_existing_instance(Some(&f));
        });
    }

    let icon = egui::IconData { rgba: winutil::app_icon_rgba(64), width: 64, height: 64 };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Shotboat")
            .with_app_id("Shotboat")
            .with_visible(false)
            .with_position([-32000.0, -32000.0])
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([640.0, 400.0])
            .with_drag_and_drop(true)
            .with_icon(icon),
        persist_window: false,
        ..Default::default()
    };
    let r = eframe::run_native("Shotboat", options, Box::new(|cc| Ok(Box::new(editor::Editor::new(cc)))));
    if let Err(e) = r {
        eprintln!("{e}");
    }
    shell::send(shell::Cmd::Quit);
}
