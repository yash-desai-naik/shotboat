//! Capture context: which app a screenshot came from, a cleaned-up title, a headline found by
//! OCR, and safe folder/file names built from all of that.

use crate::winutil::{self, OcrLine, hwnd};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ctx {
    /// Friendly application name ("Google Chrome", "Microsoft Teams").
    pub app: String,
    /// Executable file name ("chrome.exe").
    pub exe: String,
    /// Raw window title.
    pub title: String,
    /// How it was captured: area, window, fullscreen, scrolling, …
    pub mode: String,
}

// ---------------------------------------------------------------- Win32 lookups

fn class_name(h: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn process_path(h: HWND) -> Option<String> {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let ph = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let r = QueryFullProcessImageNameW(ph, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(ph);
        r.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// FileDescription (or ProductName) from an executable's version resource.
fn file_description(path: &str) -> Option<String> {
    use windows::Win32::Storage::FileSystem::*;
    unsafe {
        let wp = winutil::wide(path);
        let size = GetFileVersionInfoSizeW(PCWSTR(wp.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(wp.as_ptr()), None, size, data.as_mut_ptr() as *mut _).ok()?;
        let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let mut langs: Vec<(u16, u16)> = vec![];
        if VerQueryValueW(data.as_ptr() as *const _, w!("\\VarFileInfo\\Translation"), &mut ptr, &mut len).as_bool() && len >= 4 {
            let t = std::slice::from_raw_parts(ptr as *const u16, (len / 2) as usize);
            for c in t.chunks_exact(2) {
                langs.push((c[0], c[1]));
            }
        }
        langs.extend([(0x0409, 0x04B0), (0x0409, 0x04E4), (0x0000, 0x04B0)]);
        for key in ["FileDescription", "ProductName"] {
            for (l, cp) in &langs {
                let q = winutil::wide(&format!("\\StringFileInfo\\{l:04x}{cp:04x}\\{key}"));
                if VerQueryValueW(data.as_ptr() as *const _, PCWSTR(q.as_ptr()), &mut ptr, &mut len).as_bool() && len > 1 {
                    let s = std::slice::from_raw_parts(ptr as *const u16, len as usize);
                    let v = String::from_utf16_lossy(s).trim_end_matches('\0').trim().to_string();
                    if !v.is_empty() {
                        return Some(v);
                    }
                }
            }
        }
        None
    }
}

/// Windows that are part of the shell, not an app the user was looking at.
fn is_shell_window(h: HWND) -> bool {
    matches!(class_name(h).as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW" | "NotifyIconOverflowWindow")
}

fn own_window(h: HWND) -> bool {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid == std::process::id()
}

/// Context for a top-level window. Never fails: unknown parts stay empty.
pub fn from_hwnd(hv: isize, mode: &str) -> Ctx {
    let h = hwnd(hv);
    let title = winutil::window_title(h);
    let mut ctx = Ctx { mode: mode.into(), title: title.clone(), ..Default::default() };
    if hv == 0 {
        return ctx;
    }
    if is_shell_window(h) {
        ctx.app = "Desktop".into();
        return ctx;
    }
    if let Some(path) = process_path(h) {
        let exe = path.rsplit(['\\', '/']).next().unwrap_or(&path).to_string();
        ctx.exe = exe.clone();
        ctx.app = match exe.to_ascii_lowercase().as_str() {
            // UWP / packaged apps all run in a host process: the app is in the title
            "applicationframehost.exe" => last_title_segment(&title).unwrap_or_default(),
            "explorer.exe" => "File Explorer".into(),
            _ => file_description(&path).unwrap_or_else(|| exe.trim_end_matches(".exe").trim_end_matches(".EXE").to_string()),
        };
    }
    if ctx.app.is_empty() {
        ctx.app = last_title_segment(&title).unwrap_or_default();
    }
    // Installed web apps (PWAs) run in the browser's process, but their window title doesn't end
    // in the browser's name the way a normal browser window's does: file them under the web app.
    if is_browser(&ctx.exe) && !title.is_empty() && clean_title(&title, &ctx.app, &ctx.exe) == title.trim() {
        if let Some(web_app) = last_title_segment(&title) {
            ctx.app = web_app.trim_end_matches("(PWA)").trim().to_string();
        }
    }
    ctx
}

fn is_browser(exe: &str) -> bool {
    matches!(exe.to_ascii_lowercase().as_str(), "chrome.exe" | "msedge.exe" | "brave.exe" | "vivaldi.exe" | "opera.exe" | "arc.exe")
}

/// Top-level window (of another app) under a screen point, in z-order.
pub fn window_at(x: i32, y: i32) -> Option<isize> {
    winutil::list_windows(std::process::id())
        .into_iter()
        .find(|(h, r)| r.contains(x, y) && !is_shell_window(hwnd(*h)))
        .map(|(h, _)| h)
}

/// Context for "whatever the user was looking at" on one monitor: the foreground window if it is
/// on that monitor (and isn't the taskbar, the desktop or one of ours), otherwise the topmost
/// window at the monitor's centre.
pub fn foreground_on(mon: winutil::R, mode: &str) -> Ctx {
    let (x, y) = (mon.x + mon.w / 2, mon.y + mon.h / 2);
    let fg = winutil::foreground_window();
    let on_monitor = winutil::window_bounds(hwnd(fg)).is_some_and(|r| mon.contains(r.x + r.w / 2, r.y + r.h / 2));
    let usable = fg != 0 && on_monitor && !own_window(hwnd(fg)) && !is_shell_window(hwnd(fg));
    let h = if usable { Some(fg) } else { window_at(x, y) };
    match h {
        Some(h) => from_hwnd(h, mode),
        None => Ctx { app: "Desktop".into(), mode: mode.into(), ..Default::default() },
    }
}

// ---------------------------------------------------------------- pure helpers

const SEPARATORS: [&str; 4] = [" - ", " — ", " – ", " | "];

fn split_title(title: &str) -> Vec<String> {
    let mut parts = vec![title.to_string()];
    for sep in SEPARATORS {
        parts = parts.iter().flat_map(|p| p.split(sep).map(|s| s.to_string()).collect::<Vec<_>>()).collect();
    }
    parts.into_iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
}

fn last_title_segment(title: &str) -> Option<String> {
    split_title(title).pop()
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

/// Strip the app's own name (and similar trailing noise) from a window title:
/// "Inbox (3) - you@x.com - Outlook" + app "Outlook" → "Inbox (3) - you@x.com".
pub fn clean_title(title: &str, app: &str, exe: &str) -> String {
    let mut parts = split_title(title);
    let app_n = norm(app);
    let exe_n = norm(exe.trim_end_matches(".exe"));
    let matches_app = |p: &str| {
        let n = norm(p);
        !n.is_empty()
            && ((!app_n.is_empty() && (n == app_n || app_n.contains(&n) || n.contains(&app_n)))
                || (!exe_n.is_empty() && (n == exe_n || n.contains(&exe_n))))
    };
    while parts.len() > 1 && parts.last().is_some_and(|p| matches_app(p)) {
        parts.pop();
    }
    if parts.len() == 1 && matches_app(&parts[0]) {
        return String::new();
    }
    // browsers add "and 3 more pages"
    let s = parts.join(" - ");
    s.trim_end_matches(|c: char| c == '-' || c.is_whitespace()).to_string()
}

/// The most prominent text (largest type, near the top) — used to name full-screen captures by
/// what they show. Wrapped headings (consecutive lines of similar size) are joined first.
pub fn headline(lines: &[OcrLine], image_height: f32) -> Option<String> {
    let mut hs: Vec<f32> = lines.iter().filter(|l| l.height > 0.0).map(|l| l.height).collect();
    if hs.len() < 2 {
        return None;
    }
    hs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = hs[hs.len() / 2];
    // group wrapped lines: similar height, left-aligned, directly below the block's last line
    let mut sorted: Vec<&OcrLine> = lines.iter().filter(|l| l.height > 0.0 && !l.text.trim().is_empty()).collect();
    sorted.sort_by(|a, b| a.y.partial_cmp(&b.y).unwrap());
    // (text, max height, top, last line's height, last line's y, left x)
    let mut groups: Vec<(String, f32, f32, f32, f32, f32)> = vec![];
    for l in sorted {
        let found = groups.iter_mut().find(|g| {
            let m = g.3.max(l.height);
            (g.3 - l.height).abs() <= 0.3 * m && l.y - g.4 > 0.5 * m && l.y - g.4 <= 2.2 * m && (l.x - g.5).abs() <= 1.5 * m
        });
        match found {
            Some(g) => {
                g.0.push(' ');
                g.0.push_str(l.text.trim());
                g.1 = g.1.max(l.height);
                g.3 = l.height;
                g.4 = l.y;
            }
            None => groups.push((l.text.trim().to_string(), l.height, l.y, l.height, l.y, l.x)),
        }
    }
    let blocks: Vec<(String, f32, f32)> = groups.into_iter().map(|g| (g.0, g.1, g.2)).collect();
    let good = |b: &&(String, f32, f32)| {
        let t = b.0.as_str();
        let n = t.chars().count();
        let letters = t.chars().filter(|c| c.is_alphabetic()).count();
        t.split_whitespace().count() >= 2 && n >= 8 && letters * 2 >= n && b.2 < image_height * 0.6
    };
    let best = blocks.iter().filter(good).max_by(|a, b| a.1.partial_cmp(&b.1).unwrap())?;
    (best.1 >= median * 1.3).then(|| {
        let t: String = best.0.chars().take(100).collect();
        t.trim().to_string()
    })
}

/// One path segment (folder or file stem) that Windows will accept.
pub fn sanitize_segment(s: &str, max_chars: usize) -> String {
    let mut out: String = s
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if out.chars().count() > max_chars {
        out = out.chars().take(max_chars).collect();
    }
    let out = out.trim_end_matches(['.', ' ']).trim_start().to_string();
    if out.is_empty() {
        return "Untitled".into();
    }
    let stem = out.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit());
    if reserved { format!("_{out}") } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_titles() {
        assert_eq!(clean_title("Inbox - Google Chrome", "Google Chrome", "chrome.exe"), "Inbox");
        assert_eq!(clean_title("main.rs - shotboat - Visual Studio Code", "Visual Studio Code", "Code.exe"), "main.rs - shotboat");
        assert_eq!(clean_title("Calculator", "Calculator", ""), "");
        assert_eq!(clean_title("Chat | CF Node Team | Microsoft Teams", "Microsoft Teams", "ms-teams.exe"), "Chat - CF Node Team");
        assert_eq!(clean_title("Untitled - Notepad", "Notepad", "Notepad.exe"), "Untitled");
        assert_eq!(clean_title("", "X", "x.exe"), "");
    }

    #[test]
    fn sanitizes_hostile_names() {
        assert_eq!(sanitize_segment("a/b\\c:d*e?f\"g<h>i|j", 80), "a b c d e f g h i j");
        assert_eq!(sanitize_segment("CON", 80), "_CON");
        assert_eq!(sanitize_segment("nul.txt", 80), "_nul.txt");
        assert_eq!(sanitize_segment("com7", 80), "_com7");
        assert_eq!(sanitize_segment("compiler", 80), "compiler");
        assert_eq!(sanitize_segment("trailing dots...  ", 80), "trailing dots");
        assert_eq!(sanitize_segment("..", 80), "Untitled");
        assert_eq!(sanitize_segment("   ", 80), "Untitled");
        assert_eq!(sanitize_segment("tab\there\nnewline", 80), "tab here newline");
        assert_eq!(sanitize_segment(&"x".repeat(300), 60).len(), 60);
        assert_eq!(sanitize_segment("..\\..\\Windows", 80), ".. .. Windows");
    }

    #[test]
    fn finds_headline() {
        let l = |t: &str, h: f32, y: f32| OcrLine { text: t.into(), height: h, y, x: 10.0 };
        let lines = vec![
            l("File Edit View", 11.0, 5.0),
            l("Quarterly revenue report", 28.0, 120.0),
            l("Some body text here", 12.0, 200.0),
            l("more body text", 12.0, 220.0),
            l("BIG FOOTER AT THE BOTTOM", 40.0, 950.0),
        ];
        assert_eq!(headline(&lines, 1000.0).as_deref(), Some("Quarterly revenue report"));
        // a heading that wraps onto two lines is read as one
        let wrapped = vec![
            l("menu item", 11.0, 5.0),
            l("[High] CM-2 - GET /api/settings caches caller's JWT for whole", 21.0, 247.0),
            OcrLine { text: "Comments".into(), height: 22.0, y: 262.0, x: 900.0 },
            l("company (24h)", 25.0, 282.0),
            l("body text one", 12.0, 330.0),
            l("body text two", 12.0, 350.0),
            l("body text three", 12.0, 370.0),
            l("body text four", 12.0, 390.0),
            l("body text five", 12.0, 410.0),
        ];
        assert_eq!(headline(&wrapped, 1080.0).as_deref(), Some("[High] CM-2 - GET /api/settings caches caller's JWT for whole company (24h)"));
        // no line stands out → no headline
        let flat = vec![l("alpha beta gamma", 12.0, 10.0), l("delta epsilon zeta", 12.0, 30.0), l("eta theta iota", 12.0, 50.0)];
        assert_eq!(headline(&flat, 1000.0), None);
    }
}
