//! The Library view: every capture, searchable by app, window title and recognised text.

use super::*;

const CARD_W: f32 = 236.0;
const THUMB_H: f32 = 140.0;
const CARD_H: f32 = THUMB_H + 64.0;
const GAP: f32 = 12.0;

impl Editor {
    pub(super) fn toggle_library(&mut self) {
        self.finish_text();
        self.view_library = !self.view_library;
        if self.view_library {
            self.lib.loaded = false;
            self.lib.focus_search = true;
        }
    }

    fn open_entry(&mut self, e: &Entry) {
        match image::open(&e.path) {
            Ok(img) => self.open_with(img.to_rgba8(), None, Some(e.id.clone()), Some(e.path.clone().into())),
            Err(err) => self.notify(&format!("Can't open {}: {err}", e.path)),
        }
    }

    fn thumb(&mut self, ctx: &Context, e: &Entry, budget: &mut u32) -> Option<TextureHandle> {
        if let Some(t) = self.lib.thumbs.get(&e.id) {
            return t.clone();
        }
        if *budget == 0 {
            return None;
        }
        *budget -= 1;
        let tp = library::thumb_path(&e.id);
        let img = image::open(&tp).ok().map(|i| i.to_rgba8()).or_else(|| {
            // no thumbnail yet (or deleted): make one from the file
            let full = image::open(&e.path).ok()?.to_rgba8();
            let k = (480.0 / full.width() as f32).min(360.0 / full.height() as f32).min(1.0);
            Some(image::imageops::thumbnail(&full, ((full.width() as f32 * k) as u32).max(1), ((full.height() as f32 * k) as u32).max(1)))
        });
        let tex = img.map(|i| {
            let ci = ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], i.as_raw());
            ctx.load_texture(format!("thumb-{}", e.id), ci, TextureOptions::LINEAR)
        });
        self.lib.thumbs.insert(e.id.clone(), tex.clone());
        tex
    }

    pub(super) fn library_ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if !self.lib.scanned {
            self.lib.scanned = true;
            library::rescan();
        }
        if !self.lib.loaded {
            self.lib.entries = library::load();
            self.lib.loaded = true;
            // thumbnails may have changed (a save refreshes them): reload lazily
            self.lib.thumbs.clear();
        }
        let s = settings::get();

        // ---- header
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.heading("Library");
            ui.add_space(8.0);
            let r = ui.add(
                TextEdit::singleline(&mut self.lib.query)
                    .hint_text("Search apps, window titles and text in screenshots…   e.g. invoice app:chrome")
                    .desired_width(460.0),
            );
            if self.lib.focus_search {
                r.request_focus();
                self.lib.focus_search = false;
            }
            if !self.lib.query.is_empty() && ui.small_button("✕").on_hover_text("Clear").clicked() {
                self.lib.query.clear();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.doc.is_some() && ui.button("Back to editor").on_hover_text("Esc").clicked() {
                    self.view_library = false;
                }
                if ui.button("Rescan").on_hover_text("Add images in the save folder that aren't in the library yet").clicked() {
                    library::rescan();
                }
                if ui.button("Open folder").on_hover_text(&s.save_folder).clicked() {
                    let _ = std::fs::create_dir_all(&s.save_folder);
                    let _ = std::process::Command::new("explorer.exe").arg(&s.save_folder).spawn();
                }
            });
        });
        if !s.library {
            ui.colored_label(Color32::from_rgb(255, 200, 120), "The library is turned off in Settings, so new captures aren't being filed.");
        } else if !s.library_ocr {
            ui.weak("Text recognition is off in Settings: search covers apps and titles only.");
        }
        ui.add_space(4.0);

        // ---- apps
        let mut apps: Vec<(String, usize)> = vec![];
        for e in &self.lib.entries {
            match apps.iter_mut().find(|(a, _)| *a == e.app) {
                Some(x) => x.1 += 1,
                None => apps.push((e.app.clone(), 1)),
            }
        }
        apps.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        Panel::left("lib_apps").resizable(false).exact_size(190.0).show(ui, |ui| {
            ScrollArea::vertical().id_salt("apps").show(ui, |ui| {
                if ui.selectable_label(self.lib.app.is_none(), format!("All screenshots  ({})", self.lib.entries.len())).clicked() {
                    self.lib.app = None;
                }
                ui.separator();
                for (a, n) in &apps {
                    let name = if a.is_empty() { "Other" } else { a.as_str() };
                    if ui.selectable_label(self.lib.app.as_deref() == Some(a.as_str()), format!("{name}  ({n})")).clicked() {
                        self.lib.app = Some(a.clone());
                    }
                }
            });
        });

        // ---- results
        let hits: Vec<Entry> = library::search(&self.lib.entries, &self.lib.query, self.lib.app.as_deref()).into_iter().cloned().collect();
        CentralPanel::default().show(ui, |ui| {
            if self.lib.entries.is_empty() {
                ui.centered_and_justified(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "No screenshots in the library yet.\n\nEvery capture is filed here under the app it came from, with its text recognised,\nso you can find it later by app, window title or anything that was on screen.\n\nTry {} now.",
                            if s.hotkeys.area.is_empty() { "an area capture".into() } else { s.hotkeys.area.clone() }
                        ))
                        .size(15.0)
                        .color(Color32::from_gray(150)),
                    );
                });
                return;
            }
            ui.weak(format!("{} screenshot{}", hits.len(), if hits.len() == 1 { "" } else { "s" }));
            ui.add_space(4.0);
            let cols = (((ui.available_width() + GAP) / (CARD_W + GAP)).floor() as usize).max(1);
            let rows = hits.len().div_ceil(cols);
            let mut budget = 6u32;
            let mut open: Option<Entry> = None;
            let query = self.lib.query.clone();
            ScrollArea::vertical().id_salt("grid").auto_shrink([false, false]).show_rows(ui, CARD_H + GAP, rows, |ui, range| {
                for row in range {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = GAP;
                        for e in hits.iter().skip(row * cols).take(cols) {
                            if let Some(x) = self.card(ui, &ctx, e, &query, &mut budget) {
                                open = Some(x);
                            }
                        }
                    });
                    ui.add_space(GAP);
                }
            });
            if budget == 0 {
                ctx.request_repaint(); // keep loading thumbnails
            }
            if let Some(e) = open {
                self.open_entry(&e);
            }
        });

        // ---- delete confirmation
        if let Some(e) = self.lib.confirm_delete.clone() {
            let mut keep_open = true;
            Window::new("Move to Recycle Bin?").collapsible(false).resizable(false).show(&ctx, |ui| {
                ui.label(&e.path);
                ui.horizontal(|ui| {
                    if ui.button("Move to Recycle Bin").clicked() {
                        match library::delete(&e.id) {
                            Ok(()) => self.toast("Moved to the Recycle Bin"),
                            Err(err) => self.toast(&format!("{err}")),
                        }
                        self.lib.loaded = false;
                        keep_open = false;
                    }
                    if ui.button("Cancel").clicked() {
                        keep_open = false;
                    }
                });
            });
            if !keep_open {
                self.lib.confirm_delete = None;
            }
        }
    }

    /// One result card. Returns the entry if it should be opened.
    fn card(&mut self, ui: &mut Ui, ctx: &Context, e: &Entry, query: &str, budget: &mut u32) -> Option<Entry> {
        let (rect, resp) = ui.allocate_exact_size(vec2(CARD_W, CARD_H), Sense::click());
        if !ui.is_rect_visible(rect) {
            return None;
        }
        let hovered = resp.hovered();
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 8.0, if hovered { Color32::from_rgb(48, 48, 54) } else { Color32::from_rgb(38, 38, 43) });
        let thumb_area = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(CARD_W - 16.0, THUMB_H - 8.0));
        p.rect_filled(thumb_area, 4.0, Color32::from_rgb(24, 24, 27));
        if let Some(t) = self.thumb(ctx, e, budget) {
            let sz = t.size_vec2();
            let k = (thumb_area.width() / sz.x).min(thumb_area.height() / sz.y);
            let r = Rect::from_center_size(thumb_area.center(), sz * k);
            p.image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        let mut y = thumb_area.max.y + 6.0;
        let title = if e.context.is_empty() { file_stem(&e.path) } else { e.context.clone() };
        let g = one_line(&p, title, 13.5, Color32::WHITE, CARD_W - 16.0);
        let line = g.size().y;
        p.galley(pos2(rect.min.x + 8.0, y), g, Color32::WHITE);
        y += line + 3.0;
        let when = e.time.get(..16).unwrap_or(&e.time);
        let app = if e.app.is_empty() { "Other" } else { e.app.as_str() };
        let g = one_line(&p, format!("{app} · {when}"), 11.5, Color32::from_gray(150), CARD_W - 16.0);
        p.galley(pos2(rect.min.x + 8.0, y), g, Color32::WHITE);
        y += 16.0;
        if let Some(sn) = (!query.is_empty()).then(|| library::snippet(e, query)).flatten() {
            let g = one_line(&p, sn, 11.0, Color32::from_rgb(255, 200, 120), CARD_W - 16.0);
            p.galley(pos2(rect.min.x + 8.0, y), g, Color32::WHITE);
        } else if !e.ocr_done && settings::get().library_ocr {
            p.text(pos2(rect.min.x + 8.0, y), Align2::LEFT_TOP, "reading text…", FontId::proportional(11.0), Color32::from_gray(110));
        }
        let resp = resp.on_hover_text(format!("{}\n{} × {} · {}", e.path, e.w, e.h, e.mode));
        let mut open = None;
        if resp.clicked() {
            open = Some(e.clone());
        }
        resp.context_menu(|ui| {
            if ui.button("Open in editor").clicked() {
                open = Some(e.clone());
                ui.close();
            }
            if ui.button("Copy image").clicked() {
                match image::open(&e.path) {
                    Ok(i) => {
                        let _ = winutil::clipboard_set_image(&i.to_rgba8());
                        shell::toast("Copied");
                    }
                    Err(err) => shell::toast(format!("{err}")),
                }
                ui.close();
            }
            if ui.add_enabled(!e.text.is_empty(), Button::new("Copy recognised text")).clicked() {
                let _ = winutil::clipboard_set_text(&e.text);
                shell::toast("Text copied");
                ui.close();
            }
            if ui.button("Pin").clicked() {
                if let Ok(i) = image::open(&e.path) {
                    shell::send(Cmd::Pin { img: i.to_rgba8(), at: None });
                }
                ui.close();
            }
            if ui.button("Show in folder").clicked() {
                winutil::show_in_folder(std::path::Path::new(&e.path));
                ui.close();
            }
            ui.separator();
            if ui.button("Move to Recycle Bin…").clicked() {
                self.lib.confirm_delete = Some(e.clone());
                ui.close();
            }
        });
        open
    }
}

/// Text laid out on a single line, cut with "…" when it doesn't fit.
fn one_line(p: &Painter, text: String, size: f32, color: Color32, width: f32) -> std::sync::Arc<Galley> {
    let mut job = text::LayoutJob::simple(text, FontId::proportional(size), color, width);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    p.layout_job(job)
}

fn file_stem(p: &str) -> String {
    std::path::Path::new(p).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}
