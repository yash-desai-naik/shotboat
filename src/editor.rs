//! The screenshot editor (egui): annotation tools, selection/crop, zoom/pan, ruler,
//! colour picking, OCR/QR, backdrop, copy/save/pin/drag-out and settings.

mod library_ui;

use crate::library::{self, Entry};
use crate::measure;
use crate::render::{self, Ann, Backdrop, Kind};
use crate::settings::{self, Settings};
use crate::shell::{self, Cmd};
use crate::winutil;
use crate::{AppMsg, app_rx};
use eframe::egui::*;
use image::RgbaImage;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Select,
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
}

const TOOLS: &[(Tool, &str, &str, Key)] = &[
    (Tool::Select, "Select", "V", Key::V),
    (Tool::Arrow, "Arrow", "A", Key::A),
    (Tool::Line, "Line", "L", Key::L),
    (Tool::Rect, "Rect", "R", Key::R),
    (Tool::Oval, "Oval", "O", Key::O),
    (Tool::Text, "Text", "T", Key::T),
    (Tool::Marker, "Highlight", "H", Key::H),
    (Tool::Pen, "Pen", "P", Key::P),
    (Tool::Counter, "Step", "N", Key::N),
    (Tool::Blur, "Blur", "B", Key::B),
    (Tool::Pixelate, "Pixelate", "X", Key::X),
    (Tool::Erase, "Erase", "E", Key::E),
    (Tool::Spotlight, "Spotlight", "S", Key::S),
    (Tool::Magnifier, "Magnify", "M", Key::M),
    (Tool::Ruler, "Ruler", "U", Key::U),
];

impl Tool {
    fn kind(self) -> Option<Kind> {
        Some(match self {
            Tool::Arrow => Kind::Arrow,
            Tool::Line => Kind::Line,
            Tool::Rect => Kind::Rect,
            Tool::Oval => Kind::Oval,
            Tool::Text => Kind::Text,
            Tool::Marker => Kind::Marker,
            Tool::Pen => Kind::Pen,
            Tool::Counter => Kind::Counter,
            Tool::Blur => Kind::Blur,
            Tool::Pixelate => Kind::Pixelate,
            Tool::Erase => Kind::Erase,
            Tool::Spotlight => Kind::Spotlight,
            Tool::Magnifier => Kind::Magnifier,
            Tool::Select | Tool::Ruler => return None,
        })
    }
}

const PALETTE: [Color32; 9] = [
    Color32::from_rgb(255, 59, 48),
    Color32::from_rgb(255, 149, 0),
    Color32::from_rgb(255, 214, 10),
    Color32::from_rgb(52, 199, 89),
    Color32::from_rgb(0, 122, 255),
    Color32::from_rgb(175, 82, 222),
    Color32::from_rgb(255, 45, 146),
    Color32::from_rgb(20, 20, 22),
    Color32::from_rgb(255, 255, 255),
];

#[derive(Clone)]
struct Doc {
    base: Arc<RgbaImage>,
    anns: Vec<Ann>,
    crop: Option<Rect>,
    backdrop: Backdrop,
    origin: Option<(i32, i32)>,
    file: Option<std::path::PathBuf>,
    /// library id of this capture (its file may still be being written)
    capture_id: Option<String>,
}

impl Doc {
    fn new(img: RgbaImage, origin: Option<(i32, i32)>) -> Doc {
        Doc { base: Arc::new(img), anns: vec![], crop: None, backdrop: Backdrop::default(), origin, file: None, capture_id: None }
    }
    fn full(&self) -> Rect {
        Rect::from_min_size(Pos2::ZERO, vec2(self.base.width() as f32, self.base.height() as f32))
    }
    fn bounds(&self) -> Rect {
        self.crop.unwrap_or_else(|| self.full())
    }
    fn pad(&self) -> f32 {
        if self.backdrop.on { self.backdrop.padding.round() } else { 0.0 }
    }
    fn export(&self) -> RgbaImage {
        let r = render::render(&self.base, &self.anns, &[]);
        let c = if self.crop.is_some() { render::crop(&r, self.bounds()) } else { r };
        render::apply_backdrop(&c, &self.backdrop)
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Style {
    color: Color32,
    width: f32,
    fill: bool,
    text_size: f32,
    text_style: u8,
    arrow_style: u8,
    blur: f32,
    pixel: f32,
    opacity: f32,
    shade: f32,
    counter_r: f32,
    mag_zoom: f32,
    marker_w: f32,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            color: PALETTE[0],
            width: 4.0,
            fill: false,
            text_size: 28.0,
            text_style: 1,
            arrow_style: 0,
            blur: 10.0,
            pixel: 10.0,
            opacity: 1.0,
            shade: 0.55,
            counter_r: 16.0,
            mag_zoom: 2.0,
            marker_w: 22.0,
        }
    }
}

enum Drag {
    None,
    Drawing(Ann),
    Moving { idx: usize, last: Pos2 },
    Handle { idx: usize, hx: u8, hy: u8 },
    Callout { idx: usize },
    Marquee { start: Pos2 },
    Pan,
}

#[derive(Clone, Copy, PartialEq)]
enum RulerAxis {
    H,
    V,
    Both,
}

struct Tiles {
    tiles: Vec<(TextureHandle, Rect)>,
    nearest: bool,
}

pub struct Editor {
    doc: Option<Doc>,
    undo: Vec<Doc>,
    redo: Vec<Doc>,
    history: Vec<Doc>,
    hist_pos: Option<usize>,
    tool: Tool,
    style: Style,
    counter_next: u32,
    zoom: f32,
    pan: Vec2,
    canvas: Rect,
    reset_view: bool,
    rendered: Option<Arc<RgbaImage>>,
    disp_size: Vec2,
    tiles: Option<Tiles>,
    dirty: bool,
    selection: Option<Rect>,
    selected: Option<usize>,
    drag: Drag,
    editing: Option<usize>,
    hidden: Option<usize>,
    ruler: Option<RulerAxis>,
    ruler_tol: u32,
    hover_img: Option<Pos2>,
    settings_open: bool,
    draft: Settings,
    cheats_open: bool,
    status: (String, f64),
    ocr_rx: Option<Receiver<String>>,
    text_window: Option<(String, String)>,
    quitting: bool,
    visible: bool,
    rx: Receiver<AppMsg>,
    hwnd: isize,
    on_top: bool,
    startup_hide: u8,
    auto_view: bool,
    tab_keys: Vec<Modifiers>,
    view_library: bool,
    lib: LibView,
}

#[derive(Default)]
struct LibView {
    entries: Vec<Entry>,
    loaded: bool,
    query: String,
    app: Option<String>,
    thumbs: std::collections::HashMap<String, Option<TextureHandle>>,
    focus_search: bool,
    confirm_delete: Option<Entry>,
    /// looked for untracked images in the save folder this session
    scanned: bool,
}

impl Editor {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Editor {
        let mut hwnd = 0isize;
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(h) = cc.window_handle() {
            if let RawWindowHandle::Win32(w) = h.as_raw() {
                hwnd = w.hwnd.get();
            }
        }
        shell::EDITOR_HWND.store(hwnd, Ordering::SeqCst);
        crate::EGUI_CTX.set(cc.egui_ctx.clone()).ok();
        let mut visuals = Visuals::dark();
        visuals.panel_fill = Color32::from_rgb(30, 30, 34);
        visuals.window_fill = Color32::from_rgb(36, 36, 40);
        visuals.selection.bg_fill = Color32::from_rgb(255, 69, 96);
        cc.egui_ctx.set_visuals(visuals);
        Editor {
            doc: None,
            undo: vec![],
            redo: vec![],
            history: vec![],
            hist_pos: None,
            tool: Tool::Select,
            style: Style::default(),
            counter_next: 1,
            zoom: 1.0,
            pan: Vec2::ZERO,
            canvas: Rect::NOTHING,
            reset_view: true,
            rendered: None,
            disp_size: Vec2::ZERO,
            tiles: None,
            dirty: true,
            selection: None,
            selected: None,
            drag: Drag::None,
            editing: None,
            hidden: None,
            ruler: None,
            ruler_tol: 10,
            hover_img: None,
            settings_open: false,
            draft: settings::get(),
            cheats_open: false,
            status: (String::new(), 0.0),
            ocr_rx: None,
            text_window: None,
            quitting: false,
            visible: false,
            rx: app_rx(),
            hwnd,
            on_top: false,
            startup_hide: 4,
            auto_view: true,
            tab_keys: vec![],
            view_library: false,
            lib: LibView::default(),
        }
    }

    // ------------------------------------------------------------ doc management

    fn open(&mut self, img: RgbaImage, origin: Option<(i32, i32)>) {
        self.open_with(img, origin, None, None);
    }

    fn open_with(&mut self, img: RgbaImage, origin: Option<(i32, i32)>, capture_id: Option<String>, file: Option<std::path::PathBuf>) {
        self.view_library = false;
        if let Some(d) = self.doc.take() {
            self.history.push(d);
            if self.history.len() > 20 {
                self.history.remove(0);
            }
        }
        self.hist_pos = None;
        let mut d = Doc::new(img, origin);
        d.capture_id = capture_id;
        d.file = file;
        self.doc = Some(d);
        self.after_doc_change();
    }

    fn after_doc_change(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.selection = None;
        self.selected = None;
        self.editing = None;
        self.hidden = None;
        self.drag = Drag::None;
        self.ruler = None;
        self.counter_next = 1;
        self.reset_view = true;
        self.dirty = true;
    }

    fn checkpoint(&mut self) {
        if let Some(d) = &self.doc {
            self.undo.push(d.clone());
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
    }

    fn undo(&mut self) {
        self.finish_text();
        if let Some(prev) = self.undo.pop() {
            if let Some(cur) = self.doc.replace(prev) {
                self.redo.push(cur);
            }
            self.selected = None;
            self.dirty = true;
        }
    }

    fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            if let Some(cur) = self.doc.replace(next) {
                self.undo.push(cur);
            }
            self.selected = None;
            self.dirty = true;
        }
    }

    fn history_step(&mut self, dir: i32) {
        if self.history.is_empty() {
            self.toast("No other screenshots in history");
            return;
        }
        let len = self.history.len();
        let pos = self.hist_pos.unwrap_or(len);
        let new = (pos as i32 + dir).clamp(0, len as i32 - 1) as usize;
        if Some(new) == self.hist_pos {
            return;
        }
        let d = self.history[new].clone();
        if self.hist_pos.is_none() {
            if let Some(cur) = self.doc.take() {
                self.history.push(cur);
            }
        }
        self.hist_pos = Some(new);
        self.doc = Some(d);
        self.after_doc_change();
        self.toast(&format!("Screenshot {} of {}", new + 1, self.history.len()));
    }

    fn toast(&mut self, s: &str) {
        self.status = (s.to_string(), 0.0);
    }

    fn notify(&mut self, s: &str) {
        self.toast(s);
        shell::toast(s);
    }

    // ------------------------------------------------------------ coordinates

    fn disp_offset(&self) -> Vec2 {
        match &self.doc {
            Some(d) => vec2(d.pad(), d.pad()) - d.bounds().min.to_vec2(),
            None => Vec2::ZERO,
        }
    }
    fn to_screen(&self, p: Pos2) -> Pos2 {
        self.canvas.min + self.pan + (p + self.disp_offset()).to_vec2() * self.zoom
    }
    fn to_img(&self, s: Pos2) -> Pos2 {
        ((s - self.canvas.min - self.pan) / self.zoom - self.disp_offset()).to_pos2()
    }
    fn rect_to_screen(&self, r: Rect) -> Rect {
        Rect::from_min_max(self.to_screen(r.min), self.to_screen(r.max))
    }

    fn ppp(&self, ctx: &Context) -> f32 {
        ctx.pixels_per_point()
    }

    fn fit(&mut self) {
        if self.disp_size.x <= 0.0 || self.canvas.width() <= 0.0 {
            return;
        }
        let m = 24.0;
        let z = ((self.canvas.width() - m) / self.disp_size.x).min((self.canvas.height() - m) / self.disp_size.y);
        self.zoom = z.max(0.01);
        self.center();
    }
    fn center(&mut self) {
        let size = self.disp_size * self.zoom;
        self.pan = (self.canvas.size() - size) * 0.5;
    }
    fn set_zoom_at(&mut self, z: f32, at: Pos2) {
        self.auto_view = false;
        let z = z.clamp(0.02, 64.0);
        let d = (at - self.canvas.min - self.pan) / self.zoom;
        self.zoom = z;
        self.pan = at - self.canvas.min - d * z;
    }
    fn zoom_to_img_rect(&mut self, r: Rect) {
        let off = self.disp_offset();
        let r = r.translate(off);
        let z = ((self.canvas.width() - 40.0) / r.width().max(1.0)).min((self.canvas.height() - 40.0) / r.height().max(1.0));
        self.zoom = z.clamp(0.02, 64.0);
        self.auto_view = false;
        self.pan = self.canvas.size() * 0.5 - r.center().to_vec2() * self.zoom;
    }

    // ------------------------------------------------------------ rendering

    fn skip_list(&self) -> Vec<usize> {
        let mut v = vec![];
        if let Some(i) = self.hidden {
            v.push(i);
        }
        if let Some(i) = self.editing {
            v.push(i);
        }
        v
    }

    fn rebuild(&mut self, ctx: &Context) {
        let Some(doc) = &self.doc else {
            self.tiles = None;
            self.rendered = None;
            return;
        };
        let r = render::render(&doc.base, &doc.anns, &self.skip_list());
        let c = if doc.crop.is_some() { render::crop(&r, doc.bounds()) } else { r.clone() };
        let d = render::apply_backdrop(&c, &doc.backdrop);
        self.rendered = Some(Arc::new(r));
        self.disp_size = vec2(d.width() as f32, d.height() as f32);
        let nearest = self.zoom * self.ppp(ctx) >= 2.0;
        let opts = TextureOptions {
            magnification: if nearest { TextureFilter::Nearest } else { TextureFilter::Linear },
            minification: TextureFilter::Linear,
            mipmap_mode: Some(TextureFilter::Linear),
            ..TextureOptions::LINEAR
        };
        const T: u32 = 4096;
        let mut tiles = vec![];
        let mut y = 0;
        while y < d.height() {
            let th = T.min(d.height() - y);
            let mut x = 0;
            while x < d.width() {
                let tw = T.min(d.width() - x);
                let sub = image::imageops::crop_imm(&d, x, y, tw, th).to_image();
                let ci = ColorImage::from_rgba_unmultiplied([tw as usize, th as usize], sub.as_raw());
                let tex = ctx.load_texture(format!("tile{x}_{y}"), ci, opts);
                tiles.push((tex, Rect::from_min_size(pos2(x as f32, y as f32), vec2(tw as f32, th as f32))));
                x += T;
            }
            y += T;
        }
        self.tiles = Some(Tiles { tiles, nearest });
        self.dirty = false;
    }

    fn pixel_at(&self, p: Pos2) -> Option<[u8; 3]> {
        let img = self.rendered.as_ref()?;
        let (x, y) = (p.x.floor(), p.y.floor());
        if x < 0.0 || y < 0.0 || x >= img.width() as f32 || y >= img.height() as f32 {
            return None;
        }
        Some(measure::px(img, x as u32, y as u32))
    }

    // ------------------------------------------------------------ actions

    fn export_selection_or_all(&self) -> Option<RgbaImage> {
        let doc = self.doc.as_ref()?;
        if let Some(sel) = self.selection {
            let r = render::render(&doc.base, &doc.anns, &[]);
            return Some(render::crop(&r, sel.intersect(doc.bounds())));
        }
        Some(doc.export())
    }

    fn copy(&mut self) {
        self.finish_text();
        if let Some(img) = self.export_selection_or_all() {
            match winutil::clipboard_set_image(&img) {
                Ok(_) => self.notify(if self.selection.is_some() { "Selection copied" } else { "Copied to clipboard" }),
                Err(e) => self.notify(&format!("Copy failed: {e}")),
            }
        }
    }

    fn save(&mut self, save_as: bool) {
        self.finish_text();
        let Some(doc) = &self.doc else { return };
        let img = doc.export();
        let s = settings::get();
        // a fresh capture is being filed in the library: save over that file
        let mut doc_file = doc.file.clone();
        if !save_as && doc_file.is_none() {
            if let Some(id) = &doc.capture_id {
                doc_file = library::wait_path(id, std::time::Duration::from_secs(20));
                if doc_file.is_none() && settings::get().library {
                    self.notify("Still filing this capture in the library — try saving again in a moment");
                    return;
                }
            }
        }
        let capture_id = doc.capture_id.clone();
        let target = if save_as {
            // default: the current file's name, else a plain name from the template
            let (name, dir) = match &doc.file {
                Some(f) => (
                    f.file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default(),
                    f.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_else(|| s.save_folder.clone()),
                ),
                None => (settings::plain_stem(&s.filename_template, winutil::local_time()), s.save_folder.clone()),
            };
            winutil::save_file_dialog(self.hwnd, &name, &dir)
        } else {
            doc_file
        };
        let reindex_img = img.clone();
        let res = match target {
            Some(p) => winutil::save_image(&img, &p, s.jpeg_quality).map(|_| p),
            None if save_as => return,
            None => winutil::save_to_folder(&img),
        };
        match res {
            Ok(p) => {
                if let Some(d) = &mut self.doc {
                    if d.file.is_none() || !save_as {
                        d.file = Some(p.clone());
                    }
                }
                // keep the library's thumbnail and text in step with what's on disk
                if let Some(id) = capture_id.filter(|_| !save_as) {
                    library::reindex(&id, reindex_img);
                }
                self.notify(&format!("Saved {}", p.display()));
            }
            Err(e) => self.notify(&format!("Save failed: {e}")),
        }
    }

    fn pin(&mut self) {
        self.finish_text();
        let Some(doc) = &self.doc else { return };
        let img = self.export_selection_or_all().unwrap();
        let at = if !doc.backdrop.on {
            doc.origin.map(|(x, y)| {
                let off = self.selection.map(|s| s.min).unwrap_or(doc.bounds().min);
                (x + off.x as i32, y + off.y as i32)
            })
        } else {
            None
        };
        shell::send(Cmd::Pin { img, at });
    }

    fn ocr(&mut self) {
        let Some(img) = self.export_selection_or_all() else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        self.ocr_rx = Some(rx);
        self.toast("Recognizing text…");
        let keep = settings::get().ocr_keep_linebreaks;
        std::thread::spawn(move || {
            let r = match winutil::ocr(&img, keep) {
                Ok(t) if !t.is_empty() => t,
                Ok(_) => "(no text found)".into(),
                Err(e) => format!("OCR error: {e}"),
            };
            let _ = tx.send(r);
            if let Some(c) = crate::EGUI_CTX.get() {
                c.request_repaint();
            }
        });
    }

    fn qr(&mut self) {
        let Some(img) = self.export_selection_or_all() else { return };
        let codes = winutil::decode_qr(&img);
        if codes.is_empty() {
            self.notify("No QR code found");
        } else {
            let t = codes.join("\n");
            let _ = winutil::clipboard_set_text(&t);
            self.notify("QR code copied");
            self.text_window = Some(("QR code".into(), t));
        }
    }

    fn drag_out(&mut self) {
        self.finish_text();
        let Some(doc) = &self.doc else { return };
        let img = doc.export();
        let name = match &doc.file {
            Some(f) => f.file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default(),
            None => settings::plain_stem(&settings::get().filename_template, winutil::local_time()),
        };
        let dir = std::env::temp_dir().join(crate::profile::name("Shotboat"));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join(format!("{name}.png"));
        if winutil::save_image(&img, &p, 90).is_ok() {
            if let Err(e) = winutil::drag_file_out(self.hwnd, &p) {
                self.toast(&format!("Drag failed: {e}"));
            }
        }
    }

    fn crop_to_selection(&mut self) {
        let (Some(sel), Some(doc)) = (self.selection, &self.doc) else { return };
        let r = sel.intersect(doc.bounds());
        if r.width() < 2.0 || r.height() < 2.0 {
            return;
        }
        self.checkpoint();
        if let Some(d) = &mut self.doc {
            d.crop = Some(r);
        }
        self.selection = None;
        self.dirty = true;
        self.reset_view = true;
    }

    fn reset_crop(&mut self) {
        if self.doc.as_ref().is_some_and(|d| d.crop.is_some()) {
            self.checkpoint();
            if let Some(d) = &mut self.doc {
                d.crop = None;
            }
            self.dirty = true;
            self.reset_view = true;
        }
    }

    fn add_ann(&mut self, a: Ann) {
        self.checkpoint();
        if let Some(d) = &mut self.doc {
            d.anns.push(a);
            self.selected = Some(d.anns.len() - 1);
        }
        self.dirty = true;
    }

    fn add_selection_effect(&mut self, kind: Kind) {
        let Some(sel) = self.selection else { return };
        let mut a = self.new_ann(kind, sel.min);
        a.b = sel.max;
        self.add_ann(a);
        self.selection = None;
        self.selected = None;
    }

    fn delete_selected(&mut self) {
        if let Some(i) = self.selected.take() {
            self.checkpoint();
            if let Some(d) = &mut self.doc {
                if i < d.anns.len() {
                    d.anns.remove(i);
                }
            }
            self.dirty = true;
        }
    }

    fn duplicate_selected(&mut self) {
        let Some(i) = self.selected else { return };
        let Some(mut a) = self.doc.as_ref().and_then(|d| d.anns.get(i).cloned()) else { return };
        a.translate(vec2(16.0, 16.0));
        self.add_ann(a);
    }

    fn rotate(&mut self, cw: bool) {
        self.finish_text();
        let Some(doc) = &self.doc else { return };
        // flatten annotations so rotation is exact
        let flat = doc.export_flat();
        self.checkpoint();
        let img = if cw { image::imageops::rotate90(&flat) } else { image::imageops::rotate270(&flat) };
        if let Some(d) = &mut self.doc {
            d.base = Arc::new(img);
            d.anns.clear();
            d.crop = None;
        }
        self.selected = None;
        self.selection = None;
        self.dirty = true;
        self.reset_view = true;
    }

    fn paste_image(&mut self, as_new: bool) {
        let Some(img) = winutil::clipboard_get_image() else {
            self.toast("No image in the clipboard");
            return;
        };
        if as_new || self.doc.is_none() {
            self.open(img, None);
            return;
        }
        let doc = self.doc.as_ref().unwrap();
        let b = doc.bounds();
        let size = vec2(img.width() as f32, img.height() as f32);
        let f = (b.width() * 0.8 / size.x).min(b.height() * 0.8 / size.y).min(1.0);
        let r = Rect::from_center_size(b.center(), size * f);
        let mut a = Ann::new(Kind::Image, r.min);
        a.b = r.max;
        a.image = Some(Arc::new(img));
        self.add_ann(a);
        self.tool = Tool::Select;
    }

    fn new_ann(&mut self, kind: Kind, p: Pos2) -> Ann {
        let s = self.style;
        let mut a = Ann::new(kind, p);
        a.color = s.color;
        a.width = s.width;
        a.fill = s.fill;
        a.opacity = s.opacity;
        match kind {
            Kind::Text => {
                a.size = s.text_size;
                a.style = s.text_style;
            }
            Kind::Arrow => a.style = s.arrow_style,
            Kind::Blur => a.size = s.blur,
            Kind::Pixelate => a.size = s.pixel,
            Kind::Spotlight => a.opacity = s.shade,
            Kind::Counter => {
                a.size = s.counter_r;
                a.text = self.counter_next.to_string();
            }
            Kind::Magnifier => a.size = s.mag_zoom,
            Kind::Marker => {
                a.width = s.marker_w;
                a.opacity = 0.9;
                if s.color == PALETTE[0] {
                    a.color = PALETTE[2];
                }
            }
            Kind::Ruler => a.width = 2.0,
            _ => {}
        }
        a
    }

    fn finish_text(&mut self) {
        if let Some(i) = self.editing.take() {
            if let Some(d) = &mut self.doc {
                if d.anns.get(i).is_some_and(|a| a.text.trim().is_empty()) {
                    d.anns.remove(i);
                    self.selected = None;
                }
            }
            self.dirty = true;
        }
    }

    /// Apply the style panel's current values to the selected annotation.
    fn apply_style_to_selected(&mut self, prev: Style) {
        let s = self.style;
        let Some(i) = self.selected else { return };
        let Some(a) = self.doc.as_ref().and_then(|d| d.anns.get(i).cloned()) else { return };
        let mut b = a.clone();
        if s.color != prev.color {
            b.color = s.color;
        }
        if s.width != prev.width && b.kind != Kind::Marker {
            b.width = s.width;
        }
        if s.marker_w != prev.marker_w && b.kind == Kind::Marker {
            b.width = s.marker_w;
        }
        if s.fill != prev.fill {
            b.fill = s.fill;
        }
        if s.opacity != prev.opacity && !matches!(b.kind, Kind::Spotlight) {
            b.opacity = s.opacity;
        }
        match b.kind {
            Kind::Text => {
                b.size = s.text_size;
                b.style = s.text_style;
            }
            Kind::Arrow => b.style = s.arrow_style,
            Kind::Blur => b.size = s.blur,
            Kind::Pixelate => b.size = s.pixel,
            Kind::Spotlight => b.opacity = s.shade,
            Kind::Counter => b.size = s.counter_r,
            Kind::Magnifier => b.size = s.mag_zoom,
            _ => {}
        }
        let changed = b.color != a.color
            || b.width != a.width
            || b.fill != a.fill
            || b.opacity != a.opacity
            || b.size != a.size
            || b.style != a.style;
        if changed {
            self.checkpoint();
            if let Some(d) = &mut self.doc {
                d.anns[i] = b;
            }
            self.dirty = true;
        }
    }

    fn load_style_from(&mut self, a: &Ann) {
        self.style.color = a.color;
        match a.kind {
            Kind::Marker => self.style.marker_w = a.width,
            Kind::Text => {
                self.style.text_size = a.size;
                self.style.text_style = a.style;
            }
            Kind::Arrow => {
                self.style.arrow_style = a.style;
                self.style.width = a.width;
            }
            Kind::Blur => self.style.blur = a.size,
            Kind::Pixelate => self.style.pixel = a.size,
            Kind::Spotlight => self.style.shade = a.opacity,
            Kind::Counter => self.style.counter_r = a.size,
            Kind::Magnifier => {
                self.style.mag_zoom = a.size;
                self.style.width = a.width;
            }
            _ => {
                self.style.width = a.width;
                self.style.fill = a.fill;
            }
        }
        if !matches!(a.kind, Kind::Spotlight) {
            self.style.opacity = a.opacity;
        }
    }

    fn hide_window(&mut self, ctx: &Context) {
        self.finish_text();
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        self.visible = false;
        self.settings_open = false;
    }

    fn esc_close(&mut self, ctx: &Context) {
        let s = settings::get();
        if self.doc.is_some() {
            if s.esc_copy {
                self.copy();
            }
            if s.esc_save {
                self.save(false);
            }
        }
        self.hide_window(ctx);
    }

    // ------------------------------------------------------------ messages

    fn poll_messages(&mut self, ctx: &Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                AppMsg::Open { img, origin, capture_id, file } => {
                    crate::log(&format!("editor got Open {}x{}", img.width(), img.height()));
                    self.open_with(img, origin, capture_id, file);
                    self.show(ctx);
                }
                AppMsg::Archived { id, path } => {
                    for d in self.doc.iter_mut().chain(self.history.iter_mut()) {
                        if d.capture_id.as_deref() == Some(id.as_str()) && d.file.is_none() {
                            d.file = Some(path.clone());
                        }
                    }
                    self.lib.loaded = false;
                }
                AppMsg::LibraryChanged => self.lib.loaded = false,
                AppMsg::ShowLibrary => {
                    self.finish_text();
                    self.view_library = true;
                    self.lib.loaded = false;
                    self.lib.focus_search = true;
                    self.show(ctx);
                }
                AppMsg::Show => {
                    if self.doc.is_none() && settings::get().library {
                        self.view_library = true;
                        self.lib.loaded = false;
                    }
                    self.show(ctx);
                }
                AppMsg::ShowSettings => {
                    self.draft = settings::get();
                    self.settings_open = true;
                    self.show(ctx);
                }
                AppMsg::OpenFile => {
                    self.show(ctx);
                    self.open_file_dialog();
                }
                AppMsg::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
        if let Some(rx) = &self.ocr_rx {
            if let Ok(t) = rx.try_recv() {
                self.ocr_rx = None;
                if !t.starts_with("OCR error") && t != "(no text found)" {
                    let _ = winutil::clipboard_set_text(&t);
                    self.notify("Text copied");
                } else {
                    self.notify(&t);
                }
                self.text_window = Some(("Recognized text".into(), t));
            }
        }
    }

    fn show(&mut self, ctx: &Context) {
        crate::log(&format!("editor show visible={} hwnd={}", self.visible, self.hwnd));
        if !self.visible {
            let h = self.hwnd;
            if h != 0 {
                shell::show_editor_window(h, None);
            }
        }
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        self.visible = true;
        ctx.request_repaint();
    }

    fn open_file_dialog(&mut self) {
        if let Some(p) = winutil::open_file_dialog(self.hwnd) {
            self.open_path(&p);
        }
    }

    fn open_path(&mut self, p: &std::path::Path) {
        match image::open(p) {
            Ok(img) => {
                self.open(img.to_rgba8(), None);
                if let Some(d) = &mut self.doc {
                    d.file = Some(p.to_path_buf());
                }
            }
            Err(e) => self.toast(&format!("Can't open {}: {e}", p.display())),
        }
    }
}

impl Doc {
    fn export_flat(&self) -> RgbaImage {
        let r = render::render(&self.base, &self.anns, &[]);
        if self.crop.is_some() { render::crop(&r, self.bounds()) } else { r }
    }
}

// ================================================================ UI

fn key_events(ctx: &Context) -> Vec<(Key, Modifiers)> {
    ctx.input(|i| {
        i.events
            .iter()
            .filter_map(|e| match e {
                Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
                _ => None,
            })
            .collect()
    })
}

impl eframe::App for Editor {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.poll_messages(ctx);
        // eframe shows the root window after its first frame; keep it in the tray until asked
        if self.startup_hide > 0 {
            self.startup_hide -= 1;
            if !self.visible {
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                ctx.request_repaint_after(std::time::Duration::from_millis(30));
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.hide_window(ctx);
        }
        let s = settings::get();
        if s.always_on_top != self.on_top {
            self.on_top = s.always_on_top;
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if self.on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal }));
        }
    }

    fn raw_input_hook(&mut self, ctx: &Context, raw: &mut RawInput) {
        // Tab / Shift+Tab are colour-copy shortcuts; don't let egui use them for focus.
        if !ctx.text_edit_focused() {
            raw.events.retain(|e| {
                if let Event::Key { key: Key::Tab, pressed, modifiers, .. } = e {
                    if *pressed {
                        self.tab_keys.push(*modifiers);
                    }
                    return false;
                }
                true
            });
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // buttons must not keep keyboard focus, or Space/Enter would press them
        if !ctx.text_edit_focused() {
            ctx.memory_mut(|m| {
                if let Some(f) = m.focused() {
                    m.surrender_focus(f);
                }
            });
        }
        self.handle_global_input(&ctx);
        Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
        if self.view_library {
            CentralPanel::default().show(ui, |ui| self.library_ui(ui));
        } else {
            Panel::top("styles").show(ui, |ui| self.style_bar(ui));
            Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
            CentralPanel::default().frame(Frame::NONE.fill(Color32::from_rgb(22, 22, 25))).show(ui, |ui| self.canvas_ui(ui));
        }
        self.windows(&ctx);
    }
}

impl Editor {
    fn handle_global_input(&mut self, ctx: &Context) {
        // dropped files
        let dropped: Vec<std::path::PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if let Some(p) = dropped.first() {
            self.open_path(p);
        }
        let typing = ctx.text_edit_focused();
        let events = ctx.input(|i| i.events.clone());
        let shift = ctx.input(|i| i.modifiers.shift);
        for e in &events {
            match e {
                Event::Copy if !typing => self.copy(),
                Event::Paste(_) | Event::PasteImage(_) if !typing => self.paste_image(shift),
                _ => {}
            }
        }
        if typing && self.view_library {
            for (k, m) in key_events(ctx) {
                if k == Key::Escape || (m.command && k == Key::L) {
                    ctx.memory_mut(|mem| mem.stop_text_input());
                    if self.doc.is_some() {
                        self.view_library = false;
                    } else if k == Key::Escape {
                        self.hide_window(ctx);
                    }
                }
            }
            return;
        }
        if typing {
            // text editing: Esc / Ctrl+Enter finish
            for (k, m) in key_events(ctx) {
                if k == Key::Escape || (k == Key::Enter && m.command) {
                    self.finish_text();
                    ctx.memory_mut(|mem| mem.stop_text_input());
                }
            }
            return;
        }
        if self.view_library {
            self.tab_keys.clear();
            for (k, m) in key_events(ctx) {
                if k == Key::Escape && self.doc.is_some() {
                    self.view_library = false;
                } else if k == Key::Escape {
                    self.hide_window(ctx);
                } else if m.command && k == Key::L {
                    self.toggle_library();
                } else if m.command && k == Key::F {
                    self.lib.focus_search = true;
                }
            }
            return;
        }
        for m in std::mem::take(&mut self.tab_keys) {
            self.on_key(ctx, Key::Tab, m);
        }
        for (k, m) in key_events(ctx) {
            self.on_key(ctx, k, m);
        }
    }

    fn on_key(&mut self, ctx: &Context, k: Key, m: Modifiers) {
        let cmd = m.command;
        let has_sel = self.selection.is_some();
        // chords
        if cmd {
            match (k, m.shift) {
                (Key::Z, false) => self.undo(),
                (Key::Z, true) | (Key::Y, _) => self.redo(),
                (Key::S, false) => self.save(false),
                (Key::S, true) => self.save(true),
                (Key::P, _) => self.pin(),
                (Key::L, _) => self.toggle_library(),
                (Key::O, _) => self.open_file_dialog(),
                (Key::D, _) => self.duplicate_selected(),
                (Key::W, _) => self.hide_window(ctx),
                (Key::Num1, _) => self.fit(),
                (Key::Num0, _) => {
                    let z = 1.0 / self.ppp(ctx);
                    let c = self.canvas.center();
                    self.set_zoom_at(z, c);
                }
                (Key::Num2, _) => {
                    if let Some(s) = self.selection {
                        self.zoom_to_img_rect(s);
                    }
                }
                (Key::Plus | Key::Equals, _) => {
                    let c = self.canvas.center();
                    self.set_zoom_at(self.zoom * 1.25, c);
                }
                (Key::Minus, _) => {
                    let c = self.canvas.center();
                    self.set_zoom_at(self.zoom / 1.25, c);
                }
                (Key::R, _) => self.rotate(!m.shift),
                (Key::E, _) => self.ocr(),
                (Key::OpenBracket, _) => self.history_step(-1),
                (Key::CloseBracket, _) => self.history_step(1),
                (Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown, _) if has_sel => {
                    let st = if m.shift { 10.0 } else { 1.0 };
                    let d = arrow_vec(k) * st;
                    if let Some(s) = &mut self.selection {
                        s.max += d;
                        if s.width() < 1.0 || s.height() < 1.0 {
                            s.max -= d;
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        match k {
            Key::Escape => {
                if self.ruler.is_some() {
                    self.ruler = None;
                } else if self.selected.is_some() || self.selection.is_some() {
                    self.selected = None;
                    self.selection = None;
                } else if self.tool != Tool::Select {
                    self.tool = Tool::Select;
                } else {
                    self.esc_close(ctx);
                }
            }
            Key::Delete | Key::Backspace => {
                if self.selected.is_some() {
                    self.delete_selected();
                } else if has_sel {
                    self.add_selection_effect(Kind::Erase);
                }
            }
            Key::Enter => {
                if has_sel {
                    self.crop_to_selection();
                }
            }
            Key::Tab => {
                if let Some(p) = self.hover_img {
                    let c = if m.shift {
                        self.rendered.as_ref().map(|img| measure::darkest(img, p.x.max(0.0) as u32, p.y.max(0.0) as u32, 20))
                    } else {
                        self.pixel_at(p)
                    };
                    if let Some(c) = c {
                        let t = measure::fmt_color(c, settings::get().color_format);
                        let _ = winutil::clipboard_set_text(&t);
                        self.notify(&format!("Colour copied: {t}"));
                    }
                }
            }
            Key::C if has_sel => {
                if let (Some(img), Some(s)) = (&self.rendered, self.selection) {
                    let c = measure::average_color(img, s);
                    let t = measure::fmt_color(c, settings::get().color_format);
                    let _ = winutil::clipboard_set_text(&t);
                    self.notify(&format!("Average colour copied: {t}"));
                }
            }
            Key::A if has_sel && self.tool == Tool::Select => {
                if let (Some(img), Some(s)) = (&self.rendered, self.selection) {
                    self.selection = Some(measure::auto_trim(img, s, 12));
                }
            }
            Key::B if has_sel && self.tool == Tool::Select => self.add_selection_effect(Kind::Blur),
            Key::Q if has_sel => {
                let s = self.selection.unwrap();
                self.zoom_to_img_rect(Rect::from_center_size(s.min, vec2(24.0, 24.0)));
            }
            Key::W if has_sel => {
                let s = self.selection.unwrap();
                self.zoom_to_img_rect(Rect::from_center_size(s.max, vec2(24.0, 24.0)));
            }
            Key::OpenBracket | Key::CloseBracket if has_sel => {
                let d = if m.shift { 10.0 } else { 1.0 } * if k == Key::CloseBracket { 1.0 } else { -1.0 };
                if let Some(s) = &mut self.selection {
                    let n = s.expand(d);
                    if n.width() >= 1.0 && n.height() >= 1.0 {
                        *s = n;
                    }
                }
            }
            Key::K => {
                self.toggle_backdrop();
            }
            Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown => {
                let st = if m.shift { 10.0 } else { 1.0 };
                let d = arrow_vec(k) * st;
                if let Some(i) = self.selected {
                    self.checkpoint();
                    if let Some(doc) = &mut self.doc {
                        doc.anns[i].translate(d);
                    }
                    self.dirty = true;
                } else if let Some(s) = &mut self.selection {
                    *s = s.translate(d);
                } else {
                    self.ruler = Some(if matches!(k, Key::ArrowLeft | Key::ArrowRight) { RulerAxis::H } else { RulerAxis::V });
                }
            }
            Key::Num1 | Key::Num2 | Key::Num3 | Key::Num4 | Key::Num5 | Key::Num6 | Key::Num7 | Key::Num8 | Key::Num9 => {
                let n = digit(k) as f32 / 10.0;
                let sel_kind = self.selected.and_then(|i| self.doc.as_ref().and_then(|d| d.anns.get(i).map(|a| a.kind)));
                if sel_kind == Some(Kind::Spotlight) || (sel_kind.is_none() && self.tool == Tool::Spotlight) {
                    let prev = self.style;
                    self.style.shade = n;
                    self.apply_style_to_selected(prev);
                } else if sel_kind.is_some() {
                    let prev = self.style;
                    self.style.opacity = if (n - 0.5).abs() < 0.01 && sel_kind == Some(Kind::Image) { 0.5 } else { n };
                    self.apply_style_to_selected(prev);
                } else if self.tool == Tool::Counter {
                    self.counter_next = digit(k);
                    self.toast(&format!("Next step number: {}", self.counter_next));
                }
            }
            Key::Num0 if self.tool == Tool::Counter => {
                self.counter_next = 0;
            }
            Key::F1 | Key::Questionmark => self.cheats_open = !self.cheats_open,
            Key::Z => {} // held for zoom-click
            _ => {
                if let Some((t, ..)) = TOOLS.iter().find(|(_, _, _, key)| *key == k) {
                    self.finish_text();
                    self.tool = *t;
                    self.ruler = if *t == Tool::Ruler { Some(RulerAxis::Both) } else { None };
                    if *t != Tool::Select {
                        self.selection = None;
                    }
                }
            }
        }
    }

    fn toggle_backdrop(&mut self) {
        let Some(b) = self.doc.as_ref().map(|d| d.bounds()) else { return };
        self.checkpoint();
        if let Some(d) = &mut self.doc {
            d.backdrop.on = !d.backdrop.on;
            if d.backdrop.on {
                d.backdrop.padding = (b.width().max(b.height()) * 0.07).clamp(24.0, 140.0).round();
            }
        }
        self.dirty = true;
        self.reset_view = true;
    }

    // ------------------------------------------------------------ toolbar

    fn toolbar(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let tools: &[(Tool, &str, &str, Key)] = if self.view_library { &[] } else { TOOLS };
            for (t, name, key, _) in tools {
                let r = ui.selectable_label(self.tool == *t, *name).on_hover_text(format!("{name} ({key})"));
                if r.clicked() {
                    self.finish_text();
                    self.tool = *t;
                    self.ruler = if *t == Tool::Ruler { Some(RulerAxis::Both) } else { None };
                    if *t != Tool::Select {
                        self.selection = None;
                    }
                }
            }
            ui.separator();
            let has_doc = self.doc.is_some();
            if has_doc {
                if ui.button("Copy").on_hover_text("Ctrl+C (copies the selection if there is one)").clicked() {
                    self.copy();
                }
                if ui.button("Save").on_hover_text("Ctrl+S · Save As: Ctrl+Shift+S").clicked() {
                    self.save(false);
                }
                if ui.button("Save As").clicked() {
                    self.save(true);
                }
                if ui.button("Pin").on_hover_text("Ctrl+P · float on top of all windows").clicked() {
                    self.pin();
                }
                let drag = ui.add(Button::new("Drag ⇲").sense(Sense::click_and_drag())).on_hover_text("Drag the image into another app");
                if drag.drag_started() {
                    self.drag_out();
                }
                if ui.button("OCR").on_hover_text("Ctrl+E · recognise text (selection or whole image)").clicked() {
                    self.ocr();
                }
                if ui.button("QR").on_hover_text("Decode QR codes").clicked() {
                    self.qr();
                }
                let bd_on = self.doc.as_ref().is_some_and(|d| d.backdrop.on);
                if ui.selectable_label(bd_on, "Backdrop").on_hover_text("K · gradient background, padding, shadow, corners").clicked() {
                    self.toggle_backdrop();
                }
                ui.menu_button("More", |ui| {
                    if ui.button("Undo  (Ctrl+Z)").clicked() {
                        self.undo();
                    }
                    if ui.button("Redo  (Ctrl+Shift+Z)").clicked() {
                        self.redo();
                    }
                    if ui.button("Reset crop").clicked() {
                        self.reset_crop();
                    }
                    if ui.button("Rotate clockwise  (Ctrl+R)").clicked() {
                        self.rotate(true);
                    }
                    if ui.button("Rotate counter-clockwise  (Ctrl+Shift+R)").clicked() {
                        self.rotate(false);
                    }
                    ui.separator();
                    if ui.button("Previous screenshot  (Ctrl+[)").clicked() {
                        self.history_step(-1);
                    }
                    if ui.button("Next screenshot  (Ctrl+])").clicked() {
                        self.history_step(1);
                    }
                    if ui.button("Paste image as layer  (Ctrl+V)").clicked() {
                        self.paste_image(false);
                    }
                });
            }
            ui.separator();
            if ui.selectable_label(self.view_library, "Library").on_hover_text("Ctrl+L · every capture, searchable by app, title and text").clicked() {
                self.toggle_library();
            }
            if ui.button("Open…").on_hover_text("Ctrl+O · or drop an image file here").clicked() {
                self.open_file_dialog();
            }
            if ui.button("⚙").on_hover_text("Settings").clicked() {
                self.draft = settings::get();
                self.settings_open = true;
            }
            if ui.button("?").on_hover_text("Keyboard shortcuts (F1)").clicked() {
                self.cheats_open = !self.cheats_open;
            }
        });
        ui.add_space(2.0);
    }

    fn style_bar(&mut self, ui: &mut Ui) {
        let prev = self.style;
        let sel_kind = self.selected.and_then(|i| self.doc.as_ref().and_then(|d| d.anns.get(i).map(|a| a.kind)));
        let kind = sel_kind.or(self.tool.kind());
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if let Some(bd) = self.doc.as_ref().filter(|d| d.backdrop.on).map(|d| d.backdrop.clone()) {
                let mut b = bd.clone();
                ui.label("Backdrop:");
                for (i, (c1, c2)) in render::PRESETS.iter().enumerate() {
                    let (r, p) = ui.allocate_painter(vec2(22.0, 22.0), Sense::click());
                    let rr = r.rect.shrink(2.0);
                    let mut mesh = Mesh::default();
                    mesh.colored_vertex(rr.left_top(), Color32::from_rgb(c1[0], c1[1], c1[2]));
                    mesh.colored_vertex(rr.right_top(), Color32::from_rgb(c1[0], c1[1], c1[2]));
                    mesh.colored_vertex(rr.right_bottom(), Color32::from_rgb(c2[0], c2[1], c2[2]));
                    mesh.colored_vertex(rr.left_bottom(), Color32::from_rgb(c2[0], c2[1], c2[2]));
                    mesh.add_triangle(0, 1, 2);
                    mesh.add_triangle(0, 2, 3);
                    p.add(mesh);
                    if b.preset == i {
                        p.rect_stroke(r.rect, 3.0, Stroke::new(2.0, Color32::WHITE), StrokeKind::Inside);
                    }
                    if r.clicked() {
                        b.preset = i;
                    }
                }
                ui.add(Slider::new(&mut b.padding, 0.0..=300.0).text("padding"));
                ui.add(Slider::new(&mut b.radius, 0.0..=48.0).text("corners"));
                ui.add(Slider::new(&mut b.shadow, 0.0..=80.0).text("shadow"));
                if b != bd {
                    if let Some(d) = &mut self.doc {
                        d.backdrop = b;
                    }
                    self.dirty = true;
                }
                return;
            }
            if self.tool == Tool::Select && sel_kind.is_none() {
                if let Some(s) = self.selection {
                    ui.label(format!("Selection {} × {}", s.width().round(), s.height().round()));
                    if ui.button("Crop ⏎").clicked() {
                        self.crop_to_selection();
                    }
                    if ui.button("Blur (B)").clicked() {
                        self.add_selection_effect(Kind::Blur);
                    }
                    if ui.button("Erase (Del)").clicked() {
                        self.add_selection_effect(Kind::Erase);
                    }
                    if ui.button("Auto-fit (A)").clicked() {
                        if let Some(img) = &self.rendered {
                            self.selection = Some(measure::auto_trim(img, s, 12));
                        }
                    }
                    if ui.button("Copy colour (C)").clicked() {
                        self.on_key(ui.ctx(), Key::C, Modifiers::NONE);
                    }
                    if ui.button("Zoom (Ctrl+2)").clicked() {
                        self.zoom_to_img_rect(s);
                    }
                } else {
                    ui.weak("Drag to select · Ctrl+click: select a flat object · arrows: ruler · Tab: copy colour · F1: all shortcuts");
                }
                return;
            }
            if self.tool == Tool::Ruler && sel_kind.is_none() {
                ui.weak(format!("Hover to measure, click to stamp · arrows: H/V · mouse wheel: sensitivity ({})", self.ruler_tol));
                return;
            }
            let Some(kind) = kind else { return };
            let uses_color = !matches!(kind, Kind::Blur | Kind::Pixelate | Kind::Erase | Kind::Spotlight | Kind::Image);
            if uses_color {
                for c in PALETTE {
                    let (r, p) = ui.allocate_painter(vec2(20.0, 20.0), Sense::click());
                    p.circle_filled(r.rect.center(), 8.0, c);
                    if self.style.color == c {
                        p.circle_stroke(r.rect.center(), 9.5, Stroke::new(2.0, Color32::WHITE));
                    } else {
                        p.circle_stroke(r.rect.center(), 8.0, Stroke::new(1.0, Color32::from_gray(90)));
                    }
                    if r.clicked() {
                        self.style.color = c;
                    }
                }
                ui.color_edit_button_srgba(&mut self.style.color);
                ui.separator();
            }
            match kind {
                Kind::Arrow | Kind::Line | Kind::Rect | Kind::Oval | Kind::Pen | Kind::Magnifier | Kind::Ruler => {
                    ui.add(Slider::new(&mut self.style.width, 1.0..=30.0).text("width"));
                }
                Kind::Marker => {
                    ui.add(Slider::new(&mut self.style.marker_w, 4.0..=60.0).text("width"));
                }
                _ => {}
            }
            match kind {
                Kind::Arrow => {
                    ComboBox::from_id_salt("arrow_style")
                        .selected_text(["Tapered", "Uniform", "Double"][self.style.arrow_style as usize % 3])
                        .show_ui(ui, |ui| {
                            for (i, n) in ["Tapered", "Uniform", "Double"].iter().enumerate() {
                                ui.selectable_value(&mut self.style.arrow_style, i as u8, *n);
                            }
                        });
                }
                Kind::Rect | Kind::Oval => {
                    ui.checkbox(&mut self.style.fill, "Filled");
                }
                Kind::Text => {
                    ui.add(Slider::new(&mut self.style.text_size, 10.0..=120.0).text("size"));
                    ComboBox::from_id_salt("text_style")
                        .selected_text(["Plain", "Outlined", "Label"][self.style.text_style as usize % 3])
                        .show_ui(ui, |ui| {
                            for (i, n) in ["Plain", "Outlined", "Label"].iter().enumerate() {
                                ui.selectable_value(&mut self.style.text_style, i as u8, *n);
                            }
                        });
                }
                Kind::Blur => {
                    ui.add(Slider::new(&mut self.style.blur, 2.0..=40.0).text("strength"));
                }
                Kind::Pixelate => {
                    ui.add(Slider::new(&mut self.style.pixel, 3.0..=40.0).text("block"));
                }
                Kind::Spotlight => {
                    ui.add(Slider::new(&mut self.style.shade, 0.1..=0.9).text("shade (1–9)"));
                }
                Kind::Counter => {
                    ui.add(Slider::new(&mut self.style.counter_r, 8.0..=48.0).text("size"));
                    ui.label(format!("next: {}", self.counter_next));
                    if ui.small_button("reset").clicked() {
                        self.counter_next = 1;
                    }
                }
                Kind::Magnifier => {
                    ui.add(Slider::new(&mut self.style.mag_zoom, 1.5..=8.0).text("zoom"));
                }
                Kind::Erase => {
                    ui.weak("Drag over an object to remove it (fills from surrounding pixels)");
                }
                _ => {}
            }
            if !matches!(kind, Kind::Blur | Kind::Pixelate | Kind::Erase | Kind::Spotlight) {
                ui.add(Slider::new(&mut self.style.opacity, 0.1..=1.0).text("opacity"));
            }
            if sel_kind.is_some() {
                ui.separator();
                if ui.button("Delete").clicked() {
                    self.delete_selected();
                }
            }
        });
        ui.add_space(2.0);
        if self.style != prev {
            self.apply_style_to_selected(prev);
        }
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let zr = ui.add(Label::new(format!("{:.0}%", self.zoom * self.ppp(ui.ctx()) * 100.0)).sense(Sense::click())).on_hover_text("Click: shortcuts");
            if zr.clicked() {
                self.cheats_open = !self.cheats_open;
            }
            if let Some(d) = &self.doc {
                let b = d.bounds();
                ui.label(format!("{} × {}", b.width().round(), b.height().round()));
            }
            if let Some(p) = self.hover_img {
                ui.separator();
                ui.label(format!("{}, {}", p.x.floor(), p.y.floor()));
                if let Some(c) = self.pixel_at(p) {
                    let (r, painter) = ui.allocate_painter(vec2(14.0, 14.0), Sense::hover());
                    painter.rect_filled(r.rect, 2.0, Color32::from_rgb(c[0], c[1], c[2]));
                    let fmt = settings::get().color_format;
                    let l = ui
                        .add(Label::new(measure::fmt_color(c, fmt)).sense(Sense::click()))
                        .on_hover_text(format!("Click to switch format ({}) · Tab copies", measure::COLOR_FORMATS[fmt % measure::COLOR_FORMATS.len()]));
                    if l.clicked() {
                        let mut s = settings::get();
                        s.color_format = (s.color_format + 1) % measure::COLOR_FORMATS.len();
                        settings::set(s);
                    }
                }
            }
            if let (Some(s), Some(img)) = (self.selection, &self.rendered) {
                if let Some((a, b)) = measure::dominant_two(img, s) {
                    let cr = measure::contrast_ratio(a, b);
                    let grade = if cr >= 7.0 { "AAA" } else if cr >= 4.5 { "AA" } else if cr >= 3.0 { "AA large" } else { "fail" };
                    ui.separator();
                    ui.label(format!("contrast {cr:.2}:1 {grade}"));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let t = ui.input(|i| i.time);
                if self.status.1 == 0.0 && !self.status.0.is_empty() {
                    self.status.1 = t;
                }
                if !self.status.0.is_empty() && t - self.status.1 < 4.0 {
                    ui.label(RichText::new(&self.status.0).color(Color32::from_rgb(255, 200, 120)));
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                }
            });
        });
    }

    // ------------------------------------------------------------ canvas

    fn canvas_ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let rect = ui.max_rect();
        let resized = rect.size() != self.canvas.size();
        self.canvas = rect;
        if self.doc.is_none() {
            ui.centered_and_justified(|ui| {
                let s = settings::get();
                ui.label(
                    RichText::new(format!(
                        "No screenshot yet.\n\n{} area · {} fullscreen · {} window · {} scrolling · {} OCR\n\nOr drop an image here, press Ctrl+O, or Ctrl+Shift+V to load from the clipboard.",
                        s.hotkeys.area, s.hotkeys.fullscreen, s.hotkeys.window, s.hotkeys.scrolling, s.hotkeys.ocr
                    ))
                    .size(15.0)
                    .color(Color32::from_gray(150)),
                );
            });
            return;
        }
        if self.dirty || self.tiles.is_none() {
            self.rebuild(&ctx);
        }
        if self.reset_view || (resized && self.auto_view) {
            self.reset_view = false;
            self.auto_view = true;
            let z100 = 1.0 / self.ppp(&ctx);
            let fits = self.disp_size.x * z100 <= rect.width() - 24.0 && self.disp_size.y * z100 <= rect.height() - 24.0;
            if settings::get().default_zoom_100 && fits {
                self.zoom = z100;
                self.center();
            } else {
                self.fit();
            }
        }
        // texture filter follows zoom
        let want_nearest = self.zoom * self.ppp(&ctx) >= 2.0;
        if self.tiles.as_ref().is_some_and(|t| t.nearest != want_nearest) {
            self.rebuild(&ctx);
        }

        let resp = ui.interact(rect, ui.scope_id().with("canvas"), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        // checkerboard-ish backdrop
        let img_rect = Rect::from_min_size(rect.min + self.pan, self.disp_size * self.zoom);
        painter.rect_filled(img_rect.expand(1.0), 0.0, Color32::from_gray(60));
        if let Some(t) = &self.tiles {
            for (tex, r) in &t.tiles {
                let sr = Rect::from_min_max(rect.min + self.pan + r.min.to_vec2() * self.zoom, rect.min + self.pan + r.max.to_vec2() * self.zoom);
                painter.image(tex.id(), sr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
        }

        let hover = resp.hover_pos();
        self.hover_img = hover.map(|h| self.to_img(h));

        self.handle_wheel(&ctx, &resp);
        self.handle_pointer(&ctx, &resp);
        self.paint_overlays(&ctx, &painter);
        self.text_editor(ui);

        // cursor icon
        if resp.hovered() {
            let space = ctx.input(|i| i.key_down(Key::Space));
            let icon = if matches!(self.drag, Drag::Pan) || space {
                CursorIcon::Grabbing
            } else if ctx.input(|i| i.key_down(Key::Z)) {
                CursorIcon::ZoomIn
            } else {
                match self.tool {
                    Tool::Select => CursorIcon::Default,
                    Tool::Text => CursorIcon::Text,
                    _ => CursorIcon::Crosshair,
                }
            };
            ctx.set_cursor_icon(icon);
        }
    }

    fn handle_wheel(&mut self, ctx: &Context, resp: &Response) {
        if !resp.hovered() {
            return;
        }
        let (scroll, zoom_delta, hover) = ctx.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.pointer.hover_pos()));
        let Some(at) = hover else { return };
        if self.ruler.is_some() && scroll.y != 0.0 {
            let step = if scroll.y > 0.0 { 1 } else { -1 };
            self.ruler_tol = (self.ruler_tol as i32 + step).clamp(0, 120) as u32;
            return;
        }
        if zoom_delta != 1.0 {
            self.set_zoom_at(self.zoom * zoom_delta, at);
        } else if scroll.y != 0.0 {
            self.set_zoom_at(self.zoom * (scroll.y * 0.0025).exp(), at);
        } else if scroll.x != 0.0 {
            self.pan.x += scroll.x;
        }
    }

    fn handle_pointer(&mut self, ctx: &Context, resp: &Response) {
        let (press_origin, ptr, mods, space, zkey) = ctx.input(|i| {
            (i.pointer.press_origin(), i.pointer.interact_pos(), i.modifiers, i.key_down(Key::Space), i.key_down(Key::Z))
        });
        // panning: right/middle drag or space + left drag
        if resp.dragged_by(PointerButton::Secondary) || resp.dragged_by(PointerButton::Middle) || (space && resp.dragged_by(PointerButton::Primary)) {
            self.pan += resp.drag_delta();
            self.auto_view = false;
            self.drag = Drag::Pan;
            return;
        }
        if matches!(self.drag, Drag::Pan) && !resp.dragged() {
            self.drag = Drag::None;
        }
        if zkey && resp.clicked() {
            if let Some(p) = ptr {
                let f = if mods.alt || mods.shift { 0.5 } else { 2.0 };
                self.set_zoom_at(self.zoom * f, p);
            }
            return;
        }
        let tol = 6.0 / self.zoom;

        // ---- click (press + release without moving)
        if resp.clicked_by(PointerButton::Primary) {
            let Some(sp) = ptr else { return };
            let p = self.to_img(sp);
            self.on_click(p, mods, tol);
            return;
        }

        // ---- drag start
        if resp.drag_started_by(PointerButton::Primary) {
            let start = self.to_img(press_origin.unwrap_or(ptr.unwrap_or_default()));
            self.on_drag_start(start, mods, tol);
        }
        if resp.dragged_by(PointerButton::Primary) {
            if let Some(sp) = ptr {
                let p = self.to_img(sp);
                self.on_drag(p, mods);
            }
        }
        if resp.drag_stopped_by(PointerButton::Primary) {
            self.on_drag_end();
        }
    }

    fn hit_ann(&self, p: Pos2, tol: f32) -> Option<usize> {
        let d = self.doc.as_ref()?;
        (0..d.anns.len()).rev().find(|&i| render::hit(&d.anns[i], p, tol))
    }

    fn handle_hit(&self, p: Pos2, tol: f32) -> Option<(u8, u8)> {
        let i = self.selected?;
        let a = self.doc.as_ref()?.anns.get(i)?;
        let t = tol * 1.6;
        if a.kind.is_line_like() {
            if (a.a - p).length() < t {
                return Some((0, 0));
            }
            if (a.b - p).length() < t {
                return Some((1, 1));
            }
        } else if a.kind.is_rect_like() {
            for hx in 0..2u8 {
                for hy in 0..2u8 {
                    let c = pos2(if hx == 0 { a.a.x } else { a.b.x }, if hy == 0 { a.a.y } else { a.b.y });
                    if (c - p).length() < t {
                        return Some((hx, hy));
                    }
                }
            }
        }
        None
    }

    fn on_click(&mut self, p: Pos2, mods: Modifiers, tol: f32) {
        if let Some(axis) = self.ruler {
            self.stamp_ruler(p, axis);
            return;
        }
        match self.tool {
            Tool::Select => {
                if mods.command {
                    if let Some(img) = &self.rendered {
                        if self.pixel_at(p).is_some() {
                            self.selection = Some(measure::smart_select(img, p.x as u32, p.y as u32, 12));
                            self.selected = None;
                        }
                    }
                    return;
                }
                if let Some(i) = self.hit_ann(p, tol) {
                    let a = self.doc.as_ref().unwrap().anns[i].clone();
                    if a.kind == Kind::Text && self.selected == Some(i) {
                        self.checkpoint();
                        self.editing = Some(i);
                        self.dirty = true;
                    }
                    self.selected = Some(i);
                    self.load_style_from(&a);
                    self.selection = None;
                } else {
                    self.finish_text();
                    self.selected = None;
                    self.selection = None;
                }
            }
            Tool::Text => {
                self.finish_text();
                if let Some(i) = self.hit_ann(p, tol).filter(|&i| self.doc.as_ref().unwrap().anns[i].kind == Kind::Text) {
                    self.checkpoint();
                    self.selected = Some(i);
                    self.editing = Some(i);
                    self.dirty = true;
                    return;
                }
                let mut a = self.new_ann(Kind::Text, p);
                a.a = p - vec2(0.0, a.size * 0.6);
                self.add_ann(a);
                self.editing = self.selected;
            }
            Tool::Counter => {
                let a = self.new_ann(Kind::Counter, p);
                self.add_ann(a);
                self.counter_next += 1;
            }
            Tool::Pen => {
                let a = self.new_ann(Kind::Pen, p);
                self.add_ann(a);
            }
            _ => {
                // clicking an existing object with a drawing tool selects it
                if let Some(i) = self.hit_ann(p, tol) {
                    let a = self.doc.as_ref().unwrap().anns[i].clone();
                    self.selected = Some(i);
                    self.load_style_from(&a);
                } else {
                    self.selected = None;
                }
            }
        }
    }

    fn on_drag_start(&mut self, p: Pos2, mods: Modifiers, tol: f32) {
        self.finish_text();
        if self.ruler.is_some() && self.tool != Tool::Ruler {
            self.ruler = None;
        }
        // handles of the selected annotation take priority in every tool
        if let Some((hx, hy)) = self.handle_hit(p, tol) {
            self.checkpoint();
            let idx = self.selected.unwrap();
            self.hidden = Some(idx);
            self.dirty = true;
            self.drag = Drag::Handle { idx, hx, hy };
            return;
        }
        if let Some(i) = self.selected {
            if let Some(a) = self.doc.as_ref().and_then(|d| d.anns.get(i)) {
                if a.kind == Kind::Magnifier && (p - a.c).length() <= a.mag_radius() {
                    self.checkpoint();
                    self.hidden = Some(i);
                    self.dirty = true;
                    self.drag = Drag::Callout { idx: i };
                    return;
                }
            }
        }
        let grab = if self.tool == Tool::Select || self.selected.is_some_and(|i| self.hit_ann(p, tol) == Some(i)) {
            self.hit_ann(p, tol)
        } else {
            None
        };
        if let Some(mut i) = grab {
            self.checkpoint();
            if mods.alt {
                // Alt+drag duplicates
                let a = self.doc.as_ref().unwrap().anns[i].clone();
                if let Some(d) = &mut self.doc {
                    d.anns.push(a);
                    i = d.anns.len() - 1;
                }
            }
            let a = self.doc.as_ref().unwrap().anns[i].clone();
            self.load_style_from(&a);
            self.selected = Some(i);
            self.hidden = Some(i);
            self.dirty = true;
            self.drag = Drag::Moving { idx: i, last: p };
            return;
        }
        match self.tool {
            Tool::Select => {
                self.selected = None;
                self.drag = Drag::Marquee { start: p };
                self.selection = Some(Rect::from_two_pos(p, p));
            }
            Tool::Ruler | Tool::Text | Tool::Counter => {}
            t => {
                let kind = t.kind().unwrap();
                self.selected = None;
                let mut a = self.new_ann(kind, p);
                if kind == Kind::Ruler {
                    a.width = 2.0;
                }
                self.drag = Drag::Drawing(a);
            }
        }
    }

    fn on_drag(&mut self, p: Pos2, mods: Modifiers) {
        let bounds = self.doc.as_ref().map(|d| d.full()).unwrap_or(Rect::EVERYTHING);
        match &mut self.drag {
            Drag::Drawing(a) => {
                let mut q = p;
                if mods.shift {
                    q = constrain(a.kind, a.a, p);
                }
                if a.kind == Kind::Pen {
                    if a.points.last().is_none_or(|l| (*l - p).length() > 0.75) {
                        a.points.push(p);
                    }
                } else {
                    a.b = q;
                }
                if a.kind == Kind::Magnifier {
                    let r = a.rect();
                    let rad = a.mag_radius();
                    a.c = pos2(r.max.x + rad + 16.0, r.center().y);
                }
            }
            Drag::Moving { idx, last } => {
                let d = p - *last;
                *last = p;
                let i = *idx;
                if let Some(doc) = &mut self.doc {
                    doc.anns[i].translate(d);
                }
            }
            Drag::Handle { idx, hx, hy } => {
                let (i, hx, hy) = (*idx, *hx, *hy);
                if let Some(doc) = &mut self.doc {
                    let a = &mut doc.anns[i];
                    if a.kind.is_line_like() {
                        if hx == 0 {
                            a.a = if mods.shift { constrain(a.kind, a.b, p) } else { p };
                        } else {
                            a.b = if mods.shift { constrain(a.kind, a.a, p) } else { p };
                        }
                        if a.kind == Kind::Ruler {
                            a.text.clear();
                        }
                    } else {
                        if hx == 0 {
                            a.a.x = p.x;
                        } else {
                            a.b.x = p.x;
                        }
                        if hy == 0 {
                            a.a.y = p.y;
                        } else {
                            a.b.y = p.y;
                        }
                    }
                }
            }
            Drag::Callout { idx } => {
                let i = *idx;
                if let Some(doc) = &mut self.doc {
                    doc.anns[i].c = p;
                }
            }
            Drag::Marquee { start } => {
                let mut q = p;
                if mods.shift {
                    let d = p - *start;
                    let s = d.x.abs().max(d.y.abs());
                    q = *start + vec2(s * d.x.signum(), s * d.y.signum());
                }
                let r = Rect::from_two_pos(start.round(), q.round()).intersect(bounds);
                self.selection = Some(r);
            }
            _ => {}
        }
    }

    fn on_drag_end(&mut self) {
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        match drag {
            Drag::Drawing(mut a) => {
                let big_enough = match a.kind {
                    Kind::Pen => a.points.len() > 1,
                    k if k.is_line_like() => (a.b - a.a).length() > 3.0,
                    _ => a.rect().width() > 3.0 && a.rect().height() > 3.0,
                };
                if big_enough {
                    if a.kind.is_rect_like() {
                        let r = a.rect();
                        a.a = r.min;
                        a.b = r.max;
                    }
                    self.add_ann(a);
                }
            }
            Drag::Moving { .. } | Drag::Handle { .. } | Drag::Callout { .. } => {
                if let (Some(i), Some(d)) = (self.hidden, &mut self.doc) {
                    let a = &mut d.anns[i];
                    if a.kind.is_rect_like() {
                        let r = a.rect();
                        a.a = r.min;
                        a.b = r.max;
                    }
                }
                self.hidden = None;
                self.dirty = true;
            }
            Drag::Marquee { .. } => {
                if self.selection.is_some_and(|s| s.width() < 2.0 || s.height() < 2.0) {
                    self.selection = None;
                }
            }
            _ => {}
        }
    }

    fn measure_at(&self, p: Pos2, axis: RulerAxis) -> Vec<(Pos2, Pos2, u32)> {
        let Some(img) = &self.rendered else { return vec![] };
        if self.pixel_at(p).is_none() {
            return vec![];
        }
        let (x, y) = (p.x as u32, p.y as u32);
        let mut out = vec![];
        if matches!(axis, RulerAxis::H | RulerAxis::Both) {
            let (s, e) = measure::measure_axis(img, x, y, true, self.ruler_tol);
            out.push((pos2(s as f32, y as f32 + 0.5), pos2(e as f32 + 1.0, y as f32 + 0.5), e - s + 1));
        }
        if matches!(axis, RulerAxis::V | RulerAxis::Both) {
            let (s, e) = measure::measure_axis(img, x, y, false, self.ruler_tol);
            out.push((pos2(x as f32 + 0.5, s as f32), pos2(x as f32 + 0.5, e as f32 + 1.0), e - s + 1));
        }
        out
    }

    fn stamp_ruler(&mut self, p: Pos2, axis: RulerAxis) {
        let ms = self.measure_at(p, axis);
        if ms.is_empty() {
            return;
        }
        self.checkpoint();
        for (a, b, n) in ms {
            let mut r = self.new_ann(Kind::Ruler, a);
            r.b = b;
            r.width = 2.0;
            r.text = n.to_string();
            if let Some(d) = &mut self.doc {
                d.anns.push(r);
            }
        }
        self.dirty = true;
    }

    // ------------------------------------------------------------ overlays

    fn paint_overlays(&mut self, ctx: &Context, painter: &Painter) {
        let accent = Color32::from_rgb(255, 69, 96);
        // annotation being drawn / dragged
        let preview = match &self.drag {
            Drag::Drawing(a) => Some(a.clone()),
            _ => self.hidden.and_then(|i| self.doc.as_ref().and_then(|d| d.anns.get(i).cloned())),
        };
        if let Some(a) = preview {
            self.paint_preview(painter, &a);
        }
        // selected annotation outline + handles
        if let Some(i) = self.selected {
            if let Some(a) = self.doc.as_ref().and_then(|d| d.anns.get(i)).cloned() {
                let b = self.rect_to_screen(render::bounds(&a)).expand(3.0);
                if self.editing != Some(i) {
                    painter.rect_stroke(b, 2.0, Stroke::new(1.0, Color32::from_white_alpha(120)), StrokeKind::Outside);
                }
                let hs: Vec<Pos2> = if a.kind.is_line_like() {
                    vec![a.a, a.b]
                } else if a.kind.is_rect_like() {
                    vec![a.a, a.b, pos2(a.a.x, a.b.y), pos2(a.b.x, a.a.y)]
                } else {
                    vec![]
                };
                for h in hs {
                    let s = self.to_screen(h);
                    painter.circle_filled(s, 5.0, Color32::WHITE);
                    painter.circle_stroke(s, 5.0, Stroke::new(1.5, accent));
                }
            }
        }
        // marquee
        if let Some(s) = self.selection {
            let r = self.rect_to_screen(s);
            let outside = Color32::from_black_alpha(90);
            let c = self.canvas;
            painter.rect_filled(Rect::from_min_max(c.min, pos2(c.max.x, r.min.y)), 0.0, outside);
            painter.rect_filled(Rect::from_min_max(pos2(c.min.x, r.max.y), c.max), 0.0, outside);
            painter.rect_filled(Rect::from_min_max(pos2(c.min.x, r.min.y), pos2(r.min.x, r.max.y)), 0.0, outside);
            painter.rect_filled(Rect::from_min_max(pos2(r.max.x, r.min.y), pos2(c.max.x, r.max.y)), 0.0, outside);
            dashed_rect(painter, r, Color32::WHITE, Color32::BLACK);
            let label = format!("{} × {}", s.width().round(), s.height().round());
            let pos = if r.min.y > c.min.y + 22.0 { r.left_top() - vec2(0.0, 4.0) } else { r.left_bottom() + vec2(0.0, 18.0) };
            pill(painter, pos, Align2::LEFT_BOTTOM, &label);
        }
        // ruler
        if let (Some(axis), Some(p)) = (self.ruler, self.hover_img) {
            if matches!(self.drag, Drag::None) {
                for (a, b, n) in self.measure_at(p, axis) {
                    let (sa, sb) = (self.to_screen(a), self.to_screen(b));
                    painter.line_segment([sa, sb], Stroke::new(1.5, accent));
                    let perp = if (sb - sa).x.abs() > (sb - sa).y.abs() { vec2(0.0, 5.0) } else { vec2(5.0, 0.0) };
                    for e in [sa, sb] {
                        painter.line_segment([e - perp, e + perp], Stroke::new(1.5, accent));
                    }
                    let mid = sa + (sb - sa) * 0.5;
                    pill(painter, mid + vec2(8.0, -8.0), Align2::LEFT_BOTTOM, &format!("{n} px"));
                }
                if self.tool == Tool::Select && self.ruler != Some(RulerAxis::Both) {
                    pill(painter, self.canvas.left_top() + vec2(10.0, 10.0), Align2::LEFT_TOP, &format!("Ruler · sensitivity {} (wheel) · click to stamp · Esc", self.ruler_tol));
                }
            }
        }
        let _ = ctx;
    }

    fn paint_preview(&self, painter: &Painter, a: &Ann) {
        let z = self.zoom;
        let s = |p: Pos2| self.to_screen(p);
        let [r, g, b, al] = a.color.to_srgba_unmultiplied();
        let col = Color32::from_rgba_unmultiplied(r, g, b, (al as f32 * a.opacity) as u8);
        let st = Stroke::new((a.width * z).max(1.0), col);
        match a.kind {
            Kind::Line | Kind::Ruler => {
                painter.line_segment([s(a.a), s(a.b)], st);
                if a.kind == Kind::Ruler {
                    let mid = s(a.a) + (s(a.b) - s(a.a)) * 0.5;
                    pill(painter, mid, Align2::CENTER_BOTTOM, &render::ruler_label(a));
                }
            }
            Kind::Arrow => {
                let (pa, pb) = (s(a.a), s(a.b));
                let d = pb - pa;
                let len = d.length();
                if len > 1.0 {
                    let dir = d / len;
                    let perp = vec2(-dir.y, dir.x);
                    let hl = ((a.width * 4.5 + 6.0) * z).min(len * 0.8);
                    let base = pb - dir * hl;
                    painter.line_segment([pa, pb - dir * hl * 0.7], st);
                    painter.add(Shape::convex_polygon(vec![pb, base + perp * hl * 0.55, base - perp * hl * 0.55], col, Stroke::NONE));
                    if a.style == 2 {
                        let base2 = pa + dir * hl;
                        painter.add(Shape::convex_polygon(vec![pa, base2 + perp * hl * 0.55, base2 - perp * hl * 0.55], col, Stroke::NONE));
                    }
                }
            }
            Kind::Rect => {
                let r = Rect::from_two_pos(s(a.a), s(a.b));
                if a.fill {
                    painter.rect_filled(r, a.width * 1.2 * z, col);
                } else {
                    painter.rect_stroke(r, a.width * 1.2 * z, st, StrokeKind::Middle);
                }
            }
            Kind::Oval => {
                let r = Rect::from_two_pos(s(a.a), s(a.b));
                let pts: Vec<Pos2> = (0..72)
                    .map(|i| {
                        let t = i as f32 / 72.0 * std::f32::consts::TAU;
                        r.center() + vec2(t.cos() * r.width() / 2.0, t.sin() * r.height() / 2.0)
                    })
                    .collect();
                if a.fill {
                    painter.add(Shape::convex_polygon(pts, col, Stroke::NONE));
                } else {
                    painter.add(Shape::closed_line(pts, st));
                }
            }
            Kind::Marker => {
                let c = Color32::from_rgba_unmultiplied(r, g, b, 110);
                painter.line_segment([s(a.a), s(a.b)], Stroke::new(a.width * z, c));
            }
            Kind::Pen => {
                let pts: Vec<Pos2> = a.points.iter().map(|p| s(*p)).collect();
                painter.add(Shape::line(pts, st));
            }
            Kind::Counter => {
                painter.circle_filled(s(a.a), a.size * z, col);
                painter.text(s(a.a), Align2::CENTER_CENTER, &a.text, FontId::proportional(a.size * z * 1.1), Color32::WHITE);
            }
            Kind::Text => {
                painter.text(s(a.a), Align2::LEFT_TOP, &a.text, FontId::proportional(a.size * z), col);
            }
            Kind::Magnifier => {
                dashed_rect(painter, Rect::from_two_pos(s(a.a), s(a.b)), Color32::WHITE, Color32::BLACK);
                painter.circle_stroke(s(a.c), a.mag_radius() * z, st);
            }
            Kind::Image => {
                dashed_rect(painter, Rect::from_two_pos(s(a.a), s(a.b)), Color32::WHITE, Color32::BLACK);
            }
            Kind::Blur | Kind::Pixelate | Kind::Erase | Kind::Spotlight => {
                let rr = Rect::from_two_pos(s(a.a), s(a.b));
                painter.rect_filled(rr, 0.0, Color32::from_white_alpha(30));
                dashed_rect(painter, rr, Color32::WHITE, Color32::BLACK);
            }
        }
    }

    fn text_editor(&mut self, ui: &mut Ui) {
        let Some(i) = self.editing else { return };
        let Some(a) = self.doc.as_ref().and_then(|d| d.anns.get(i)).cloned() else {
            self.editing = None;
            return;
        };
        let pad = render::text_pad(&a) * self.zoom;
        let pos = self.to_screen(a.a) + vec2(pad, pad);
        let mut text = a.text.clone();
        let font = FontId::proportional((a.size * self.zoom).max(6.0));
        let [r, g, b, _] = a.color.to_srgba_unmultiplied();
        let color = if a.style == 2 { Color32::WHITE } else { Color32::from_rgb(r, g, b) };
        let mut finished = false;
        let desired_w = ((render::text_size(if text.is_empty() { "MMMM" } else { &text }, a.size).x + a.size) * self.zoom).max(60.0);
        Area::new(ui.scope_id().with(("text_edit", i))).fixed_pos(pos).order(Order::Foreground).show(ui.ctx(), |ui| {
            Frame::NONE.fill(if a.style == 2 { Color32::from_rgb(r, g, b) } else { Color32::from_black_alpha(60) }).corner_radius(4.0).show(ui, |ui| {
                let te = TextEdit::multiline(&mut text)
                    .font(font)
                    .text_color(color)
                    .frame(Frame::NONE)
                    .desired_rows(1)
                    .desired_width(desired_w)
                    .hint_text("Type…");
                let resp = ui.add(te);
                if !resp.has_focus() && !resp.lost_focus() {
                    resp.request_focus();
                }
                if resp.lost_focus() {
                    finished = true;
                }
            });
        });
        if text != a.text {
            if let Some(d) = &mut self.doc {
                d.anns[i].text = text;
            }
        }
        if finished {
            self.finish_text();
        }
    }

    // ------------------------------------------------------------ windows

    fn windows(&mut self, ctx: &Context) {
        if self.cheats_open {
            let mut open = true;
            Window::new("Keyboard shortcuts").open(&mut open).collapsible(false).resizable(true).default_width(560.0).show(ctx, |ui| {
                ScrollArea::vertical().max_height(520.0).show(ui, |ui| {
                    Grid::new("cheats").num_columns(2).striped(true).show(ui, |ui| {
                        for (k, v) in CHEATS {
                            ui.label(RichText::new(*k).strong());
                            ui.label(*v);
                            ui.end_row();
                        }
                    });
                });
            });
            self.cheats_open = open;
        }
        if let Some((title, text)) = self.text_window.clone() {
            let mut open = true;
            let mut t = text.clone();
            Window::new(title).open(&mut open).collapsible(false).default_width(480.0).show(ctx, |ui| {
                ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    ui.add(TextEdit::multiline(&mut t).desired_width(f32::INFINITY).desired_rows(8));
                });
                ui.horizontal(|ui| {
                    if ui.button("Copy").clicked() {
                        let _ = winutil::clipboard_set_text(&t);
                        shell::toast("Text copied");
                    }
                    if ui.button("Copy without line breaks").clicked() {
                        let one = t.split('\n').map(str::trim).collect::<Vec<_>>().join(" ");
                        let _ = winutil::clipboard_set_text(&one);
                        shell::toast("Text copied");
                    }
                });
            });
            self.text_window = if open { Some((self.text_window.as_ref().unwrap().0.clone(), t)) } else { None };
        }
        if self.settings_open {
            self.settings_window(ctx);
        }
    }

    fn settings_window(&mut self, ctx: &Context) {
        let mut open = true;
        let mut apply = false;
        Window::new("Settings").open(&mut open).collapsible(false).default_width(560.0).show(ctx, |ui| {
            ScrollArea::vertical().max_height(560.0).show(ui, |ui| {
                let d = &mut self.draft;
                ui.heading("After capture");
                ui.checkbox(&mut d.open_editor, "Open the editor");
                ui.checkbox(&mut d.auto_copy, "Copy to clipboard automatically");
                if !d.library {
                    ui.checkbox(&mut d.auto_save, "Save to folder automatically");
                }
                ui.label("Esc in the editor (with nothing selected):");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut d.esc_copy, "copy image");
                    ui.checkbox(&mut d.esc_save, "save image");
                    ui.weak("then close");
                });
                ui.separator();
                ui.heading("Library");
                ui.checkbox(&mut d.library, "Keep every capture in the library, filed under the app it came from");
                ui.checkbox(&mut d.library_ocr, "Recognise the text in captures so you can search for what they show");
                ui.horizontal(|ui| {
                    ui.label("Folders");
                    ui.text_edit_singleline(&mut d.folder_template);
                });
                ui.weak("Under the save folder. {app} is the app's name; {YYYY} {MM} {DD} work too; '/' adds a level. File names can use {context} (what the screenshot shows), {app} and {title}.");
                ui.weak(format!("Index and thumbnails: {}", library::data_dir().display()));
                ui.separator();
                ui.heading("Saving");
                ui.horizontal(|ui| {
                    ui.label("Folder");
                    ui.text_edit_singleline(&mut d.save_folder);
                    if ui.button("Browse…").clicked() {
                        if let Some(f) = winutil::pick_folder_dialog(self.hwnd) {
                            d.save_folder = f;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("File name");
                    ui.text_edit_singleline(&mut d.filename_template);
                });
                ui.weak(format!(
                    "Tokens: {{YYYY}} {{YY}} {{MM}} {{DD}} {{hh}} {{mm}} {{ss}} {{ms}} {{date}} {{time}}  →  {}",
                    settings::plain_stem(&d.filename_template.replace("{context}", "Login page").replace("{app}", "Google Chrome"), winutil::local_time())
                ));
                ui.horizontal(|ui| {
                    ui.label("Format");
                    ui.selectable_value(&mut d.format, "png".to_string(), "PNG");
                    ui.selectable_value(&mut d.format, "jpg".to_string(), "JPEG");
                    ui.selectable_value(&mut d.format, "auto".to_string(), "Auto (PNG for UI, JPEG for photos)");
                });
                ui.add(Slider::new(&mut d.jpeg_quality, 40..=100).text("JPEG quality"));
                ui.separator();
                ui.heading("Editor");
                ui.checkbox(&mut d.default_zoom_100, "Open at 100% when the image fits (otherwise fit to window)");
                ui.checkbox(&mut d.always_on_top, "Keep the editor window on top");
                ui.horizontal(|ui| {
                    ui.label("Colour format");
                    ComboBox::from_id_salt("cfmt").selected_text(measure::COLOR_FORMATS[d.color_format % measure::COLOR_FORMATS.len()]).show_ui(ui, |ui| {
                        for (i, n) in measure::COLOR_FORMATS.iter().enumerate() {
                            ui.selectable_value(&mut d.color_format, i, *n);
                        }
                    });
                });
                ui.checkbox(&mut d.toasts, "Show confirmation toasts");
                ui.separator();
                ui.heading("Scrolling capture & OCR");
                ui.checkbox(&mut d.scroll_auto, "Scroll automatically (otherwise you scroll by hand)");
                ui.checkbox(&mut d.scroll_reverse, "Start auto-scrolling upwards (it also turns around by itself when nothing moves)");
                ui.add(Slider::new(&mut d.max_scroll_height, 2_000..=200_000).logarithmic(true).text("max height px"));
                ui.checkbox(&mut d.ocr_keep_linebreaks, "Keep line breaks in recognised text");
                ui.horizontal(|ui| {
                    ui.label("Text recognition");
                    ui.selectable_value(&mut d.ocr_engine, "builtin".to_string(), "Built-in (best for screen text, English and other Latin-script languages)");
                    ui.selectable_value(&mut d.ocr_engine, "windows".to_string(), "Windows OCR (other scripts)");
                });
                ui.add(Slider::new(&mut d.delay_seconds, 1..=30).text("delayed capture (s)"));
                ui.separator();
                ui.heading("Global hotkeys");
                ui.weak("Examples: Ctrl+Shift+2, Alt+F1, PrintScreen, Win+Shift+S. Leave empty to disable.");
                Grid::new("hk").num_columns(2).show(ui, |ui| {
                    for (name, v) in d.hotkeys.entries_mut() {
                        ui.label(name);
                        let ok = v.trim().is_empty() || settings::parse_hotkey(v).is_some();
                        let mut te = TextEdit::singleline(v).desired_width(180.0);
                        if !ok {
                            te = te.text_color(Color32::from_rgb(255, 90, 90));
                        }
                        ui.add(te);
                        ui.end_row();
                    }
                });
                ui.separator();
                ui.checkbox(&mut d.autostart, "Start Shotboat when I sign in to Windows");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut d.check_updates, "Check for updates once a day")
                        .on_hover_text("Asks github.com for the latest Shotboat release. Nothing else is sent. This is the only time Shotboat goes online.");
                    if ui.button("Check now").clicked() {
                        crate::update::check_in_background(true);
                    }
                });
                if let Some(r) = crate::update::available() {
                    ui.horizontal(|ui| {
                        ui.label(format!("Shotboat {} is available.", r.version));
                        let label = if crate::update::is_installed() { "Update now" } else { "Open download page" };
                        if ui.button(label).clicked() {
                            crate::update::accept();
                        }
                    });
                }
                ui.weak(format!("Settings file: {}", settings::path().display()));
            });
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Save settings").clicked() {
                    apply = true;
                }
                if ui.button("Restore defaults").clicked() {
                    self.draft = Settings::default();
                }
            });
        });
        if apply {
            let old = settings::get();
            let mut new = self.draft.clone();
            new.show_lens = old.show_lens; // toggled in the overlay, not here
            if new.autostart != old.autostart {
                if let Err(e) = winutil::set_autostart(new.autostart) {
                    self.toast(&format!("Autostart failed: {e}"));
                }
            }
            let hk_changed = new.hotkeys != old.hotkeys;
            settings::set(new);
            if hk_changed {
                shell::send(Cmd::ReloadHotkeys);
            }
            self.toast("Settings saved");
            open = false;
        }
        self.settings_open = open;
    }
}

fn arrow_vec(k: Key) -> Vec2 {
    match k {
        Key::ArrowLeft => vec2(-1.0, 0.0),
        Key::ArrowRight => vec2(1.0, 0.0),
        Key::ArrowUp => vec2(0.0, -1.0),
        _ => vec2(0.0, 1.0),
    }
}

fn digit(k: Key) -> u32 {
    match k {
        Key::Num0 => 0,
        Key::Num1 => 1,
        Key::Num2 => 2,
        Key::Num3 => 3,
        Key::Num4 => 4,
        Key::Num5 => 5,
        Key::Num6 => 6,
        Key::Num7 => 7,
        Key::Num8 => 8,
        _ => 9,
    }
}

/// Shift-constrain: lines snap to 45°, boxes become squares.
fn constrain(kind: Kind, a: Pos2, p: Pos2) -> Pos2 {
    let d = p - a;
    if kind.is_line_like() || kind == Kind::Pen {
        let ang = d.y.atan2(d.x);
        let snap = (ang / (std::f32::consts::PI / 4.0)).round() * (std::f32::consts::PI / 4.0);
        let len = d.length();
        a + vec2(snap.cos() * len, snap.sin() * len)
    } else {
        let s = d.x.abs().max(d.y.abs());
        a + vec2(s * d.x.signum(), s * d.y.signum())
    }
}

fn dashed_rect(p: &Painter, r: Rect, c1: Color32, c2: Color32) {
    let pts = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
    p.add(Shape::line(pts.to_vec(), Stroke::new(1.0, c2)));
    p.extend(Shape::dashed_line(&pts, Stroke::new(1.0, c1), 5.0, 5.0));
}

fn pill(p: &Painter, pos: Pos2, anchor: Align2, text: &str) {
    let galley = p.layout_no_wrap(text.to_string(), FontId::proportional(12.0), Color32::WHITE);
    let r = anchor.anchor_size(pos, galley.size() + vec2(12.0, 6.0));
    p.rect_filled(r, 5.0, Color32::from_rgba_unmultiplied(20, 20, 24, 230));
    p.galley(r.min + vec2(6.0, 3.0), galley, Color32::WHITE);
}

const CHEATS: &[(&str, &str)] = &[
    ("V A L R O T H P N B X E S M U", "Select, Arrow, Line, Rect, Oval, Text, Highlight, Pen, Step, Blur, Pixelate, Erase, Spotlight, Magnify, Ruler"),
    ("Drag (Select)", "Select an area · Shift: square"),
    ("Ctrl+click", "Select a flat-coloured object"),
    ("Enter", "Crop to selection"),
    ("Delete", "Delete object · with a selection: erase the area"),
    ("B / C / A", "Blur selection / copy its average colour / auto-fit selection to content"),
    ("Arrows", "Move selection or object (Shift ×10) · nothing selected: ruler"),
    ("Ctrl+Arrows", "Resize selection (Shift ×10)"),
    ("[ ]", "Shrink / grow selection by 1 px (Shift ×10)"),
    ("Q / W", "Zoom to selection's top-left / bottom-right corner"),
    ("Tab / Shift+Tab", "Copy colour under cursor / darkest colour nearby"),
    ("Ruler", "Hover to measure, wheel = sensitivity, click = stamp"),
    ("1–9", "Spotlight shade · opacity of selected object · next step number"),
    ("Shift while drawing", "45° lines, squares and circles"),
    ("Alt+drag object", "Duplicate it"),
    ("Ctrl+D", "Duplicate selected object"),
    ("Ctrl+C / Ctrl+S / Ctrl+Shift+S", "Copy (selection or all) / Save / Save as"),
    ("Ctrl+P", "Pin on screen"),
    ("Ctrl+E", "OCR: copy text"),
    ("Ctrl+V / Ctrl+Shift+V", "Paste image as a layer / open clipboard image"),
    ("Ctrl+O", "Open file (or drop a file on the window)"),
    ("Ctrl+Z / Ctrl+Shift+Z", "Undo / Redo"),
    ("Ctrl+R / Ctrl+Shift+R", "Rotate clockwise / counter-clockwise"),
    ("K", "Backdrop (gradient, padding, shadow, rounded corners)"),
    ("Ctrl+[ / Ctrl+]", "Previous / next screenshot"),
    ("Wheel, Ctrl+wheel", "Zoom at cursor"),
    ("Right/middle drag, Space+drag", "Pan"),
    ("Z+click (Alt: out)", "Zoom in at a point"),
    ("Ctrl+1 / Ctrl+0 / Ctrl+2", "Fit / 100% / zoom to selection"),
    ("Ctrl+ + / Ctrl+ −", "Zoom in / out"),
    ("Esc", "Clear selection → back to Select → copy & close (configurable)"),
    ("Capture overlay", "Space: window mode · Enter: whole screen · L: magnifier on/off · hold Z: zoom · hold Ctrl: slow cursor · arrows/WASD: nudge · Tab: copy colour · Shift: square"),
];
