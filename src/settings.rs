use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct Hotkeys {
    pub area: String,
    pub fullscreen: String,
    pub window: String,
    pub active_window: String,
    pub scrolling: String,
    pub repeat: String,
    pub ocr: String,
    pub delayed: String,
    pub clipboard: String,
    pub show: String,
    pub library: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Hotkeys {
            area: "Ctrl+Shift+2".into(),
            fullscreen: "Ctrl+Shift+1".into(),
            window: "Ctrl+Shift+3".into(),
            active_window: "Ctrl+Shift+4".into(),
            scrolling: "Ctrl+Shift+5".into(),
            repeat: "Ctrl+Shift+6".into(),
            ocr: "Ctrl+Shift+7".into(),
            delayed: "Ctrl+Shift+8".into(),
            clipboard: "Ctrl+Shift+9".into(),
            show: String::new(),
            library: String::new(),
        }
    }
}

impl Hotkeys {
    pub fn entries_mut(&mut self) -> Vec<(&'static str, &mut String)> {
        vec![
            ("Area capture", &mut self.area),
            ("Fullscreen capture", &mut self.fullscreen),
            ("Window capture (pick)", &mut self.window),
            ("Active window capture", &mut self.active_window),
            ("Scrolling capture", &mut self.scrolling),
            ("Repeat last area", &mut self.repeat),
            ("OCR (copy text from screen)", &mut self.ocr),
            ("Delayed capture", &mut self.delayed),
            ("Open image from clipboard", &mut self.clipboard),
            ("Show editor", &mut self.show),
            ("Open the library", &mut self.library),
        ]
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    pub save_folder: String,
    pub filename_template: String,
    /// "png", "jpg" or "auto"
    pub format: String,
    pub jpeg_quality: u8,
    pub open_editor: bool,
    pub auto_copy: bool,
    pub auto_save: bool,
    pub esc_copy: bool,
    pub esc_save: bool,
    pub default_zoom_100: bool,
    pub always_on_top: bool,
    pub max_scroll_height: u32,
    pub scroll_reverse: bool,
    pub scroll_auto: bool,
    /// Show the magnifier lens and colour readout in the capture overlay (toggled there with L).
    pub show_lens: bool,
    /// Ask GitHub once a day whether a newer Shotboat exists (the only network access).
    pub check_updates: bool,
    pub ocr_keep_linebreaks: bool,
    pub color_format: usize,
    pub toasts: bool,
    pub autostart: bool,
    pub delay_seconds: u32,
    pub hotkeys: Hotkeys,
    /// File every capture in the library (save folder → app folder), OCR'd and searchable.
    pub library: bool,
    /// Recognise text in library captures so they can be found by what they show.
    pub library_ocr: bool,
    /// Sub-folders under the save folder; tokens {app} {YYYY} {MM} {DD}, '/' separates levels.
    pub folder_template: String,
    /// "builtin" (ocrs: best on screen text, Latin script) or "windows" (Windows OCR: any
    /// language installed in Windows)
    pub ocr_engine: String,
}

impl Default for Settings {
    fn default() -> Self {
        let pics = dirs::picture_dir().unwrap_or_else(|| PathBuf::from("."));
        Settings {
            save_folder: pics.join(crate::profile::name("Shotboat")).to_string_lossy().into_owned(),
            filename_template: "{context} {YYYY}-{MM}-{DD} at {hh}.{mm}.{ss}".into(),
            format: "png".into(),
            jpeg_quality: 90,
            open_editor: true,
            auto_copy: false,
            auto_save: false,
            esc_copy: true,
            esc_save: false,
            default_zoom_100: true,
            always_on_top: false,
            max_scroll_height: 20_000,
            scroll_reverse: false,
            scroll_auto: true,
            show_lens: false,
            check_updates: true,
            ocr_keep_linebreaks: true,
            color_format: 0,
            toasts: true,
            autostart: false,
            delay_seconds: 3,
            hotkeys: Hotkeys::default(),
            library: true,
            library_ocr: true,
            folder_template: "{app}".into(),
            ocr_engine: "builtin".into(),
        }
    }
}

static SETTINGS: OnceLock<RwLock<Settings>> = OnceLock::new();

pub fn path() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join(crate::profile::name("Shotboat")).join("settings.json")
}

/// Carry settings over from the app's working name (WinShotter) once.
fn migrate_old_settings(new: &std::path::Path) {
    if new.exists() {
        return;
    }
    let old = dirs::config_dir().unwrap_or_default().join("WinShotter").join("settings.json");
    if let Ok(t) = std::fs::read_to_string(&old) {
        // JSON escapes backslashes, so the folder appears as `\\WinShotter"` in the text
        let t = t.replace(r#"\\WinShotter""#, r#"\\Shotboat""#);
        if let Some(d) = new.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(new, t);
    }
}

fn cell() -> &'static RwLock<Settings> {
    SETTINGS.get_or_init(|| {
        migrate_old_settings(&path());
        let s = std::fs::read_to_string(path())
            .ok()
            .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default();
        RwLock::new(s)
    })
}

pub fn get() -> Settings {
    cell().read().unwrap().clone()
}

pub fn set(s: Settings) {
    let p = path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(t) = serde_json::to_string_pretty(&s) {
        let _ = std::fs::write(&p, t);
    }
    *cell().write().unwrap() = s;
}

/// Expand a filename template with local time parts.
pub fn expand_template(tpl: &str, t: (u16, u16, u16, u16, u16, u16, u16)) -> String {
    let (y, mo, d, h, mi, s, ms) = t;
    let out = tpl
        .replace("{YYYY}", &format!("{y:04}"))
        .replace("{YY}", &format!("{:02}", y % 100))
        .replace("{MM}", &format!("{mo:02}"))
        .replace("{DD}", &format!("{d:02}"))
        .replace("{hh}", &format!("{h:02}"))
        .replace("{mm}", &format!("{mi:02}"))
        .replace("{ss}", &format!("{s:02}"))
        .replace("{ms}", &format!("{ms:03}"))
        .replace("{date}", &format!("{y:04}-{mo:02}-{d:02}"))
        .replace("{time}", &format!("{h:02}.{mi:02}.{s:02}"));
    out.chars().map(|c| if r#"<>:"/\|?*"#.contains(c) { '-' } else { c }).collect()
}

/// File name from the template when there is no capture context (Save As, drag-out, previews):
/// {context} becomes "Screenshot", {app} and {title} are dropped.
pub fn plain_stem(tpl: &str, t: (u16, u16, u16, u16, u16, u16, u16)) -> String {
    let tpl = tpl.replace("{context}", "Screenshot").replace("{app}", "").replace("{title}", "");
    let name = expand_template(tpl.trim(), t);
    crate::context::sanitize_segment(&name, 120)
}

/// Pick a path in `folder` that doesn't exist yet: name.ext, name (2).ext, ...
pub fn unique_path(folder: &std::path::Path, name: &str, ext: &str) -> PathBuf {
    let mut p = folder.join(format!("{name}.{ext}"));
    let mut i = 2;
    while p.exists() {
        p = folder.join(format!("{name} ({i}).{ext}"));
        i += 1;
    }
    p
}

/// Parse "Ctrl+Shift+2" → (modifier flags, virtual key). Flags: 1 Alt, 2 Ctrl, 4 Shift, 8 Win.
pub fn parse_hotkey(s: &str) -> Option<(u32, u32)> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let mut mods = 0;
    let mut vk = None;
    for part in s.split('+').map(|p| p.trim()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= 2,
            "shift" => mods |= 4,
            "alt" => mods |= 1,
            "win" | "super" | "meta" => mods |= 8,
            k => vk = Some(key_code(k)?),
        }
    }
    Some((mods, vk?))
}

fn key_code(k: &str) -> Option<u32> {
    let b = k.as_bytes();
    if b.len() == 1 && (b[0].is_ascii_alphanumeric()) {
        return Some(b[0].to_ascii_uppercase() as u32);
    }
    if let Some(n) = k.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x70 + n - 1);
        }
    }
    Some(match k {
        "printscreen" | "prtsc" | "print" | "prtscn" => 0x2C,
        "space" => 0x20,
        "insert" | "ins" => 0x2D,
        "delete" | "del" => 0x2E,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" | "pgup" => 0x21,
        "pagedown" | "pgdn" => 0x22,
        "pause" => 0x13,
        "scrolllock" => 0x91,
        "`" | "backtick" => 0xC0,
        "-" | "minus" => 0xBD,
        "=" | "plus" => 0xBB,
        "[" => 0xDB,
        "]" => 0xDD,
        ";" => 0xBA,
        "'" => 0xDE,
        "," => 0xBC,
        "." => 0xBE,
        "/" => 0xBF,
        "\\" => 0xDC,
        _ => {
            if let Some(n) = k.strip_prefix("num").and_then(|n| n.parse::<u32>().ok()) {
                if n <= 9 {
                    return Some(0x60 + n);
                }
            }
            return None;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hotkeys() {
        assert_eq!(parse_hotkey("Ctrl+Shift+2"), Some((6, b'2' as u32)));
        assert_eq!(parse_hotkey("PrintScreen"), Some((0, 0x2C)));
        assert_eq!(parse_hotkey("Alt + F12"), Some((1, 0x7B)));
        assert_eq!(parse_hotkey("Win+Shift+s"), Some((12, b'S' as u32)));
        assert_eq!(parse_hotkey(""), None);
        assert_eq!(parse_hotkey("Ctrl+Bogus"), None);
    }

    #[test]
    fn plain_stem_has_no_tokens() {
        let s = plain_stem("{context} {YYYY}-{MM}-{DD} at {hh}.{mm}.{ss}", (2026, 3, 4, 5, 6, 7, 8));
        assert_eq!(s, "Screenshot 2026-03-04 at 05.06.07");
        assert_eq!(plain_stem("{app} {title} shot", (2026, 1, 1, 0, 0, 0, 0)), "shot");
    }

    #[test]
    fn expands_template() {
        let s = expand_template("Shot {YYYY}-{MM}-{DD} {hh}:{mm}", (2026, 3, 4, 5, 6, 7, 8));
        assert_eq!(s, "Shot 2026-03-04 05-06");
    }
}
