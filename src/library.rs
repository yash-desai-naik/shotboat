//! The screenshot library: every capture is filed under the app it came from, named by what it
//! shows, OCR'd in the background and indexed so it can be found again by app, title or text.
//!
//! Files go to `<save folder>\<App>\<context> <date>.png`. The index (append-only JSON lines) and
//! thumbnails live in `%LOCALAPPDATA%\Shotboat\library`.

use crate::context::{self, Ctx};
use crate::settings::{self, Settings};
use crate::winutil;
use anyhow::Result;
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Condvar, Mutex, OnceLock};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Entry {
    pub id: String,
    pub path: String,
    /// local time, "YYYY-MM-DD HH:MM:SS"
    pub time: String,
    pub app: String,
    pub exe: String,
    pub title: String,
    /// what the screenshot is about (cleaned title or OCR headline)
    pub context: String,
    pub mode: String,
    pub w: u32,
    pub h: u32,
    /// all recognised text
    pub text: String,
    pub ocr_done: bool,
    pub deleted: bool,
}

pub fn data_dir() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join(crate::profile::name("Shotboat")).join("library")
}
fn index_path() -> PathBuf {
    data_dir().join("index.jsonl")
}
pub fn thumb_path(id: &str) -> PathBuf {
    data_dir().join("thumbs").join(format!("{id}.jpg"))
}

// ---------------------------------------------------------------- index file

static INDEX_LOCK: Mutex<()> = Mutex::new(());

fn append(e: &Entry) -> Result<()> {
    let _g = INDEX_LOCK.lock().unwrap();
    std::fs::create_dir_all(data_dir())?;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(index_path())?;
    writeln!(f, "{}", serde_json::to_string(e)?)?;
    Ok(())
}

/// Parse index lines; later lines for the same id win. Bad/truncated lines are skipped.
pub fn parse_index(text: &str) -> Vec<Entry> {
    let mut out = parse_all(text);
    out.retain(|e| !e.deleted);
    out
}

/// Every id's latest line, including deleted ones, newest first.
fn parse_all(text: &str) -> Vec<Entry> {
    let mut by_id: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<Entry> = vec![];
    for line in text.lines() {
        let Ok(e) = serde_json::from_str::<Entry>(line) else { continue };
        if e.id.is_empty() {
            continue;
        }
        match by_id.get(&e.id) {
            Some(&i) => out[i] = e,
            None => {
                by_id.insert(e.id.clone(), out.len());
                out.push(e);
            }
        }
    }
    out.sort_by(|a, b| b.time.cmp(&a.time).then(b.id.cmp(&a.id)));
    out
}

/// All entries whose file still exists, newest first.
pub fn load() -> Vec<Entry> {
    let text = {
        let _g = INDEX_LOCK.lock().unwrap();
        std::fs::read_to_string(index_path()).unwrap_or_default()
    };
    let mut v = parse_index(&text);
    v.retain(|e| Path::new(&e.path).exists());
    v
}

pub fn find(id: &str) -> Option<Entry> {
    load().into_iter().find(|e| e.id == id)
}

// ---------------------------------------------------------------- search

/// Filter and rank entries. Every word must appear somewhere (app, title, context, text, date,
/// file name). `app:chrome` restricts to an app. Newest first.
pub fn search<'a>(entries: &'a [Entry], query: &str, app_filter: Option<&str>) -> Vec<&'a Entry> {
    let mut app_terms = vec![];
    let mut words = vec![];
    for t in query.split_whitespace() {
        let t = t.to_lowercase();
        if let Some(a) = t.strip_prefix("app:") {
            if !a.is_empty() {
                app_terms.push(a.to_string());
            }
        } else {
            words.push(t);
        }
    }
    let mut hits: Vec<(u32, &Entry)> = entries
        .iter()
        .filter(|e| app_filter.is_none_or(|a| e.app == a))
        .filter(|e| {
            let app = format!("{} {}", e.app, e.exe).to_lowercase();
            app_terms.iter().all(|a| app.contains(a.as_str()))
        })
        .filter_map(|e| {
            if words.is_empty() {
                return Some((0, e));
            }
            let meta = format!("{} {} {} {} {} {}", e.app, e.exe, e.title, e.context, e.time, file_name(&e.path)).to_lowercase();
            let text = e.text.to_lowercase();
            let mut score = 0;
            for w in &words {
                if meta.contains(w.as_str()) {
                    score += 2;
                } else if text.contains(w.as_str()) {
                    score += 1;
                } else {
                    return None;
                }
            }
            Some((score, e))
        })
        .collect();
    // newest first; ties are already in time order from load()
    hits.sort_by(|a, b| b.1.time.cmp(&a.1.time));
    hits.into_iter().map(|(_, e)| e).collect()
}

fn file_name(p: &str) -> &str {
    p.rsplit(['\\', '/']).next().unwrap_or(p)
}

/// A short excerpt of the OCR text around the first matching word.
pub fn snippet(e: &Entry, query: &str) -> Option<String> {
    // work in chars: lowercasing can change byte lengths, so byte offsets don't carry over
    let chars: Vec<char> = e.text.chars().collect();
    let lower: Vec<String> = chars.iter().map(|c| c.to_lowercase().collect()).collect();
    for w in query.split_whitespace().filter(|w| !w.starts_with("app:")) {
        let w: Vec<String> = w.chars().map(|c| c.to_lowercase().collect()).collect();
        if w.is_empty() || w.len() > lower.len() {
            continue;
        }
        if let Some(pos) = (0..=lower.len() - w.len()).find(|&i| lower[i..i + w.len()] == w[..]) {
            let start = pos.saturating_sub(30);
            let s: String = chars[start..].iter().take(90).collect();
            return Some(format!("{}{}", if start > 0 { "…" } else { "" }, s.replace('\n', " ")));
        }
    }
    None
}

// ---------------------------------------------------------------- naming

pub fn context_label(ctx: &Ctx, headline: Option<&str>) -> String {
    let cleaned = context::clean_title(&ctx.title, &ctx.app, &ctx.exe);
    let full = ctx.mode == "fullscreen";
    match (headline, cleaned.is_empty()) {
        // full-screen: what's on screen beats the window title
        (Some(h), _) if full => h.to_string(),
        (_, false) => cleaned,
        (Some(h), true) => h.to_string(),
        (None, true) => String::new(),
    }
}

/// Folder and file path for a capture. Every token value is sanitised per path segment.
pub fn plan_path(s: &Settings, ctx: &Ctx, label: &str, t: (u16, u16, u16, u16, u16, u16, u16), ext: &str) -> PathBuf {
    let app = if ctx.app.trim().is_empty() { "Other".to_string() } else { ctx.app.clone() };
    let label = if label.trim().is_empty() { app.clone() } else { label.to_string() };
    let mut dir = PathBuf::from(&s.save_folder);
    for seg in s.folder_template.split(['/', '\\']).filter(|x| !x.trim().is_empty()) {
        let v = settings::expand_template(&seg.replace("{app}", "\u{1}"), t).replace('\u{1}', &app);
        dir.push(context::sanitize_segment(&v, 60));
    }
    let stem_tpl = s.filename_template.replace("{context}", "\u{2}").replace("{app}", "\u{1}").replace("{title}", "\u{3}");
    let stem = settings::expand_template(&stem_tpl, t);
    // keep the whole path well under MAX_PATH
    let budget = 230usize.saturating_sub(dir.to_string_lossy().chars().count() + ext.len() + 8).clamp(20, 120);
    let fixed = stem.replace(['\u{1}', '\u{2}', '\u{3}'], "").chars().count();
    let room = budget.saturating_sub(fixed).max(10);
    let stem = stem
        .replace('\u{1}', &app.chars().take(room).collect::<String>())
        .replace('\u{2}', &label.chars().take(room).collect::<String>())
        .replace('\u{3}', &ctx.title.chars().take(room).collect::<String>());
    let stem = context::sanitize_segment(&stem, budget);
    settings::unique_path(&dir, &stem, ext)
}

// ---------------------------------------------------------------- worker

pub struct Job {
    pub id: String,
    pub img: RgbaImage,
    pub ctx: Ctx,
    pub time: (u16, u16, u16, u16, u16, u16, u16),
}

enum Work {
    Scan,
    Archive(Job),
    Reindex { id: String, img: RgbaImage },
}

static TX: OnceLock<Mutex<Sender<Work>>> = OnceLock::new();
static DONE: OnceLock<(Mutex<HashMap<String, Option<PathBuf>>>, Condvar)> = OnceLock::new();

fn done() -> &'static (Mutex<HashMap<String, Option<PathBuf>>>, Condvar) {
    DONE.get_or_init(|| (Mutex::new(HashMap::new()), Condvar::new()))
}

pub fn new_id(t: (u16, u16, u16, u16, u16, u16, u16)) -> String {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst) % 1000;
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}{:03}", t.0, t.1, t.2, t.3, t.4, t.5, t.6, n)
}

fn sender() -> &'static Mutex<Sender<Work>> {
    TX.get_or_init(|| {
        let (tx, rx) = channel::<Work>();
        std::thread::Builder::new()
            .name("library".into())
            .spawn(move || {
                for w in rx {
                    match w {
                        Work::Archive(job) => {
                            let id = job.id.clone();
                            if let Err(e) = archive_now(job) {
                                crate::log(&format!("library: archive failed: {e}"));
                                mark_done(&id, None);
                            }
                        }
                        Work::Reindex { id, img } => reindex_now(&id, &img),
                        Work::Scan => scan_now(),
                    }
                }
            })
            .expect("library thread");
        Mutex::new(tx)
    })
}

fn mark_done(id: &str, path: Option<PathBuf>) {
    let (m, cv) = done();
    m.lock().unwrap().insert(id.to_string(), path);
    cv.notify_all();
}

/// Queue a capture for filing. Returns its id at once; the file appears shortly after.
pub fn submit(img: RgbaImage, ctx: Ctx) -> String {
    let t = winutil::local_time();
    let id = new_id(t);
    done().0.lock().unwrap().remove(&id);
    let _ = sender().lock().unwrap().send(Work::Archive(Job { id: id.clone(), img, ctx, time: t }));
    id
}

/// After the user saves an edited version: refresh thumbnail and recognised text.
/// Look for images in the save folder that aren't in the index (copied in by hand, or an index
/// that was lost) and add them in the background.
pub fn rescan() {
    let _ = sender().lock().unwrap().send(Work::Scan);
}

/// Parse "… YYYY-MM-DD at hh.mm.ss" at the end of a file stem: (context, time).
pub fn split_stem(stem: &str) -> (String, Option<String>) {
    let b = stem.as_bytes();
    if b.len() >= 22 {
        let tail = &stem[stem.len() - 22..];
        let t = tail.as_bytes();
        let digits = |r: std::ops::Range<usize>| r.into_iter().all(|i| t[i].is_ascii_digit());
        if digits(0..4) && t[4] == b'-' && digits(5..7) && t[7] == b'-' && digits(8..10) && &tail[10..14] == " at " && digits(14..16) && t[16] == b'.' && digits(17..19) && t[19] == b'.' && digits(20..22) {
            let time = format!("{} {}:{}:{}", &tail[..10], &tail[14..16], &tail[17..19], &tail[20..22]);
            return (stem[..stem.len() - 22].trim().to_string(), Some(time));
        }
    }
    (stem.trim().to_string(), None)
}

fn local_time_of(meta: &std::fs::Metadata) -> String {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
    use windows::Win32::System::Time::FileTimeToSystemTime;
    let secs = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
    let ticks = (secs + 11_644_473_600) * 10_000_000;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut local = FILETIME::default();
    let mut st = SYSTEMTIME::default();
    unsafe {
        let _ = FileTimeToLocalFileTime(&ft, &mut local);
        let _ = FileTimeToSystemTime(&local, &mut st);
    }
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond)
}

pub fn scan_now() {
    let s = settings::get();
    let root = PathBuf::from(&s.save_folder);
    if !root.is_dir() {
        return;
    }
    let known: std::collections::HashSet<String> = {
        let _g = INDEX_LOCK.lock().unwrap();
        parse_all(&std::fs::read_to_string(index_path()).unwrap_or_default()).into_iter().map(|e| e.path.to_lowercase()).collect()
    };
    let mut found = vec![];
    let mut stack = vec![(root.clone(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for de in rd.flatten() {
            let p = de.path();
            if p.is_dir() {
                if depth < 3 {
                    stack.push((p, depth + 1));
                }
            } else if matches!(p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(), Some("png" | "jpg" | "jpeg"))
                && !known.contains(&p.to_string_lossy().to_lowercase())
            {
                found.push(p);
            }
        }
    }
    let mut added = 0;
    for p in found {
        let Ok(img) = image::open(&p) else { continue };
        let img = img.to_rgba8();
        let stem = p.file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
        let (context, time) = split_stem(&stem);
        let time = time.unwrap_or_else(|| std::fs::metadata(&p).map(|m| local_time_of(&m)).unwrap_or_default());
        let app = p
            .strip_prefix(&root)
            .ok()
            .and_then(|r| r.components().next())
            .filter(|_| p.parent() != Some(root.as_path()))
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .unwrap_or_default();
        let id = format!("import-{}", new_id(winutil::local_time()));
        save_thumb(&id, &img);
        let mut e = Entry {
            id: id.clone(),
            path: p.to_string_lossy().into_owned(),
            time,
            app: app.clone(),
            context: if context == app { String::new() } else { context },
            mode: "imported".into(),
            w: img.width(),
            h: img.height(),
            ..Default::default()
        };
        if append(&e).is_err() {
            continue;
        }
        added += 1;
        if s.library_ocr {
            e.text = ocr_text(&img).0;
            e.ocr_done = true;
            let _ = append(&e);
        }
        if added % 5 == 1 {
            crate::send_app(crate::AppMsg::LibraryChanged);
        }
    }
    if added > 0 {
        crate::log(&format!("library: added {added} untracked image(s) from the save folder"));
        crate::send_app(crate::AppMsg::LibraryChanged);
    }
}

pub fn reindex(id: &str, img: RgbaImage) {
    let _ = sender().lock().unwrap().send(Work::Reindex { id: id.into(), img });
}

/// Wait until a capture has been filed and return its path (None if filing failed or timed out).
pub fn wait_path(id: &str, timeout: std::time::Duration) -> Option<PathBuf> {
    let (m, cv) = done();
    let g = m.lock().unwrap();
    let (g, _) = cv.wait_timeout_while(g, timeout, |map| !map.contains_key(id)).unwrap();
    g.get(id).cloned().flatten()
}

fn save_thumb(id: &str, img: &RgbaImage) {
    let (w, h) = (img.width(), img.height());
    let k = (480.0 / w as f32).min(360.0 / h as f32).min(1.0);
    let t = image::imageops::thumbnail(img, ((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1));
    let p = thumb_path(id);
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = winutil::save_image(&t, &p, 80);
}

fn ocr_text(img: &RgbaImage) -> (String, Option<String>) {
    match winutil::ocr_lines(img) {
        Ok(lines) => {
            let head = context::headline(&lines, img.height() as f32);
            let text = lines.iter().map(|l| l.text.as_str()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
            (text, head)
        }
        Err(_) => (String::new(), None),
    }
}

fn archive_now(job: Job) -> Result<PathBuf> {
    let s = settings::get();
    let Job { id, img, ctx, time } = job;
    let full = ctx.mode == "fullscreen";
    // Full-screen captures are named after what they show, so OCR first; others are named from
    // the window title right away and OCR'd afterwards (the path never changes once written).
    // The headline only needs the big text, which the fast Windows engine reads well; the full
    // searchable text comes from the (slower, better) built-in engine after the file is written.
    let (text, mut head, ocr_done) = (String::new(), None, false);
    if full && s.library_ocr {
        head = winutil::ocr_lines_windows(&img).ok().and_then(|lines| context::headline(&lines, img.height() as f32));
    }
    let label = context_label(&ctx, head.as_deref());
    let ext = match s.format.as_str() {
        "jpg" | "jpeg" => "jpg",
        "auto" => winutil::auto_format(&img),
        _ => "png",
    };
    let path = plan_path(&s, &ctx, &label, time, ext);
    winutil::save_image(&img, &path, s.jpeg_quality)?;
    save_thumb(&id, &img);
    let mut e = Entry {
        id: id.clone(),
        path: path.to_string_lossy().into_owned(),
        time: format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", time.0, time.1, time.2, time.3, time.4, time.5),
        app: ctx.app.clone(),
        exe: ctx.exe.clone(),
        title: ctx.title.clone(),
        context: label,
        mode: ctx.mode.clone(),
        w: img.width(),
        h: img.height(),
        text,
        ocr_done,
        deleted: false,
    };
    append(&e)?;
    mark_done(&id, Some(path.clone()));
    crate::log(&format!("library: filed {id} ({}x{}, {})", e.w, e.h, e.mode));
    // let the editor know where the file is before the (slower) OCR pass
    crate::send_app(crate::AppMsg::Archived { id: id.clone(), path: path.clone() });
    if !ocr_done && s.library_ocr {
        let (t, _) = ocr_text(&img);
        e.text = t;
        e.ocr_done = true;
        append(&e)?;
        crate::send_app(crate::AppMsg::LibraryChanged);
    }
    Ok(path)
}

fn reindex_now(id: &str, img: &RgbaImage) {
    let Some(mut e) = find(id) else { return };
    save_thumb(id, img);
    if settings::get().library_ocr {
        e.text = ocr_text(img).0;
        e.ocr_done = true;
    }
    e.w = img.width();
    e.h = img.height();
    let _ = append(&e);
    crate::send_app(crate::AppMsg::LibraryChanged);
}

/// Move the file to the Recycle Bin and drop it from the index.
pub fn delete(id: &str) -> Result<()> {
    let Some(mut e) = find(id) else { return Ok(()) };
    winutil::recycle(Path::new(&e.path))?;
    let _ = std::fs::remove_file(thumb_path(id));
    e.deleted = true;
    append(&e)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(id: &str, time: &str, app: &str, title: &str, text: &str) -> Entry {
        Entry { id: id.into(), time: time.into(), app: app.into(), title: title.into(), context: title.into(), text: text.into(), path: format!("C:\\x\\{id}.png"), ..Default::default() }
    }

    #[test]
    fn index_last_line_wins_and_bad_lines_skipped() {
        let a = serde_json::to_string(&e("1", "2026-01-01 10:00:00", "Chrome", "A", "")).unwrap();
        let a2 = serde_json::to_string(&e("1", "2026-01-01 10:00:00", "Chrome", "A", "now with text")).unwrap();
        let b = serde_json::to_string(&e("2", "2026-01-02 10:00:00", "Teams", "B", "")).unwrap();
        let mut gone = e("3", "2026-01-03 10:00:00", "X", "C", "");
        gone.deleted = true;
        let g = serde_json::to_string(&gone).unwrap();
        let text = format!("{a}\n{b}\nnot json\n{a2}\n{g}\n{{\"id\":\"4\",\"pa");
        let v = parse_index(&text);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].id, "2"); // newest first
        assert_eq!(v[1].text, "now with text");
    }

    #[test]
    fn search_matches_all_words_and_app_filter() {
        let v = vec![
            e("1", "2026-01-01 10:00:00", "Google Chrome", "Invoice March", "total 420 USD"),
            e("2", "2026-02-01 10:00:00", "Microsoft Teams", "Standup", "invoice discussed"),
            e("3", "2026-03-01 10:00:00", "Visual Studio Code", "main.rs", "fn main"),
        ];
        let ids = |r: Vec<&Entry>| r.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(search(&v, "invoice", None)), vec!["2", "1"]);
        assert_eq!(ids(search(&v, "invoice usd", None)), vec!["1"]);
        assert_eq!(ids(search(&v, "invoice app:teams", None)), vec!["2"]);
        assert_eq!(ids(search(&v, "", Some("Visual Studio Code"))), vec!["3"]);
        assert_eq!(ids(search(&v, "2026-02", None)), vec!["2"]);
        assert!(search(&v, "nothing-like-this", None).is_empty());
        assert_eq!(snippet(&v[0], "420").unwrap(), "total 420 USD");
        // lowercasing changes byte lengths (İ → i̇): must not panic, must still find the word
        let mut u = e("9", "2026-01-01 10:00:00", "A", "B", "");
        u.text = format!("{}İstanbul ŞEHİR report", "İ".repeat(40));
        assert!(snippet(&u, "report").unwrap().ends_with("report"));
    }

    #[test]
    fn plans_safe_paths() {
        let mut s = Settings::default();
        s.save_folder = "C:\\Shots".into();
        let t = (2026, 11, 30, 9, 5, 7, 0);
        let ctx = Ctx { app: "Google Chrome".into(), exe: "chrome.exe".into(), title: "Q3 <plan>: draft? - Google Chrome".into(), mode: "area".into() };
        let label = context_label(&ctx, None);
        assert_eq!(label, "Q3 <plan>: draft?");
        let p = plan_path(&s, &ctx, &label, t, "png");
        assert_eq!(p, PathBuf::from("C:\\Shots\\Google Chrome\\Q3 plan draft 2026-11-30 at 09.05.07.png"));
        // hostile app name and empty title
        let bad = Ctx { app: "..\\..\\CON".into(), title: String::new(), mode: "window".into(), ..Default::default() };
        let p = plan_path(&s, &bad, &context_label(&bad, None), t, "png");
        assert!(p.starts_with("C:\\Shots"));
        assert_eq!(p.components().count(), PathBuf::from("C:\\Shots\\x\\y.png").components().count());
        // very long title stays under MAX_PATH
        let long = Ctx { app: "App".into(), title: "word ".repeat(200), mode: "area".into(), ..Default::default() };
        let p = plan_path(&s, &long, &context_label(&long, None), t, "png");
        assert!(p.to_string_lossy().len() < 240, "{}", p.display());
        // full-screen prefers the OCR headline
        let fs = Ctx { mode: "fullscreen".into(), ..ctx.clone() };
        assert_eq!(context_label(&fs, Some("Revenue dashboard")), "Revenue dashboard");
        // folder template with date parts
        s.folder_template = "{app}/{YYYY}-{MM}".into();
        let p = plan_path(&s, &ctx, "x", t, "png");
        assert!(p.starts_with("C:\\Shots\\Google Chrome\\2026-11"), "{}", p.display());
    }

    #[test]
    fn splits_file_stems() {
        assert_eq!(split_stem("Inbox 2026-11-30 at 12.34.54"), ("Inbox".into(), Some("2026-11-30 12:34:54".into())));
        assert_eq!(split_stem("Microsoft Teams 2026-11-30 at 12.34.54"), ("Microsoft Teams".into(), Some("2026-11-30 12:34:54".into())));
        assert_eq!(split_stem("holiday photo"), ("holiday photo".into(), None));
        assert_eq!(split_stem("2026-11-30 at 12.34.54"), ("".into(), Some("2026-11-30 12:34:54".into())));
        assert_eq!(split_stem("x 2026-1-30 at 12.34.54"), ("x 2026-1-30 at 12.34.54".into(), None));
    }

    #[test]
    fn deleted_entries_still_count_as_known() {
        let mut gone = e("1", "2026-01-01 10:00:00", "A", "B", "");
        gone.deleted = true;
        let text = serde_json::to_string(&gone).unwrap();
        assert!(parse_index(&text).is_empty());
        assert_eq!(parse_all(&text).len(), 1);
    }

    #[test]
    fn wait_path_times_out_for_unknown_id() {
        assert_eq!(wait_path("no-such-id", std::time::Duration::from_millis(20)), None);
    }
}
