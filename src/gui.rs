use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use image::RgbImage;
use photo_splitter::detect::{DetectOptions, PhotoRect, detect};
use photo_splitter::extract::extract;
use photo_splitter::io::{self, Format};
use photo_splitter::model::{Effect, Event, Hit, Item, Model, State};
use photo_splitter::pipeline::{OutputOptions, write_photos};
use photo_splitter::scan::Scan;
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

const PREVIEW_MAX: u32 = 2048;
const PALETTE: [Color32; 6] = [
    Color32::from_rgb(230, 70, 70),
    Color32::from_rgb(60, 160, 240),
    Color32::from_rgb(70, 200, 100),
    Color32::from_rgb(240, 180, 40),
    Color32::from_rgb(190, 90, 220),
    Color32::from_rgb(40, 200, 200),
];

enum Msg {
    Loaded {
        path: PathBuf,
        img: Arc<RgbImage>,
    },
    Detected {
        path: PathBuf,
        generation: u32,
        rects: Vec<PhotoRect>,
    },
    Failed {
        path: PathBuf,
        err: String,
    },
}

const PROCESS_BUTTON_H: f32 = 48.0;

struct Current {
    path: PathBuf,
    full: (u32, u32),
    /// Decoded scan (8-bit), reused when detection is re-run.
    img: Arc<RgbImage>,
    /// Downscaled copy used for the on-screen crop preview.
    small: RgbImage,
    tex: egui::TextureHandle,
}

enum Drag {
    Pan,
    Move(usize),
    Corner(usize, usize),
}

struct Batch {
    total: usize,
    done: Arc<AtomicUsize>,
    saved: Arc<AtomicUsize>,
    cancel: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    errors: Arc<Mutex<Vec<String>>>,
}

struct App {
    model: Model,
    inset: f32,
    format: Format,
    quality: u8,
    output: PathBuf,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    current: Option<Current>,
    crop_tex: Option<(String, egui::TextureHandle)>,
    zoom: f32,
    pan: Vec2,
    drag: Option<Drag>,
    batch: Option<Batch>,
    /// Height of the settings panel content without the crop preview (last frame).
    side_fixed_h: f32,
    /// Height of the always-visible Process strip (last frame).
    side_bottom_h: f32,
    /// Height of the settings below the crop preview (last frame).
    side_below_h: f32,
    /// Height/width of the displayed crop preview (0 = none shown).
    preview_aspect: f32,
}

impl App {
    fn new() -> Self {
        let (tx, rx) = channel();
        App {
            model: Model::new(),
            inset: 3.0,
            format: Format::Same,
            quality: 95,
            output: std::env::current_dir().unwrap_or_default().join("out"),
            side_fixed_h: 0.0,
            side_bottom_h: 0.0,
            side_below_h: 0.0,
            preview_aspect: 0.0,
            tx,
            rx,
            current: None,
            crop_tex: None,
            zoom: 1.0,
            pan: Vec2::ZERO,
            drag: None,
            batch: None,
        }
    }

    fn add_paths(&mut self, paths: &[PathBuf]) {
        if let Ok(files) = io::collect(paths) {
            self.model.add_files(files);
            self.reset_view();
        }
    }

    fn select(&mut self, idx: Option<usize>) {
        self.model.select(idx);
        self.reset_view();
    }

    fn reset_view(&mut self) {
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
        self.crop_tex = None;
        self.drag = None;
    }

    /// Start the work the model asks for.
    fn run_effects(&mut self, ctx: &egui::Context, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Load(path) => self.spawn_load(ctx, path),
                Effect::Detect(path) => {
                    let cached = self
                        .current
                        .as_ref()
                        .filter(|c| c.path == path)
                        .map(|c| c.img.clone());
                    self.spawn_detect(ctx, path, cached);
                }
            }
        }
    }

    fn spawn_load(&self, ctx: &egui::Context, path: PathBuf) {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let msg = match Scan::open(&path) {
                Ok(scan) => Msg::Loaded {
                    path,
                    img: Arc::new(scan.into_rgb8()),
                },
                Err(e) => Msg::Failed {
                    path,
                    err: format!("{e:#}"),
                },
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    fn spawn_detect(&self, ctx: &egui::Context, path: PathBuf, img: Option<Arc<RgbImage>>) {
        let (tx, ctx, opts, generation) = (
            self.tx.clone(),
            ctx.clone(),
            self.model.settings.opts(),
            self.model.generation,
        );
        std::thread::spawn(move || {
            let img = match img {
                Some(i) => Ok(i),
                None => Scan::open(&path).map(|scan| Arc::new(scan.into_rgb8())),
            };
            let msg = match img {
                Ok(i) => Msg::Detected {
                    path,
                    generation,
                    rects: detect(&i, &opts),
                },
                Err(e) => Msg::Failed {
                    path,
                    err: format!("{e:#}"),
                },
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    fn handle_messages(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            let event = match msg {
                Msg::Loaded { path, img } => {
                    if self.model.selected_entry().map(|e| &e.path) == Some(&path) {
                        self.show_scan(ctx, path.clone(), img);
                    }
                    Event::Loaded { path }
                }
                Msg::Detected {
                    path,
                    generation,
                    rects,
                } => Event::Detected {
                    path,
                    generation,
                    rects,
                },
                Msg::Failed { path, err } => Event::Failed { path, err },
            };
            let effects = self.model.on_event(event);
            self.run_effects(ctx, effects);
        }
    }

    /// Build the preview texture for a freshly decoded scan.
    fn show_scan(&mut self, ctx: &egui::Context, path: PathBuf, img: Arc<RgbImage>) {
        let (fw, fh) = img.dimensions();
        let small = if fw.max(fh) > PREVIEW_MAX {
            let s = PREVIEW_MAX as f32 / fw.max(fh) as f32;
            image::imageops::resize(
                &*img,
                (fw as f32 * s).round() as u32,
                (fh as f32 * s).round() as u32,
                image::imageops::FilterType::Triangle,
            )
        } else {
            (*img).clone()
        };
        let color = egui::ColorImage::from_rgb(
            [small.width() as usize, small.height() as usize],
            small.as_raw(),
        );
        let tex = ctx.load_texture("scan", color, egui::TextureOptions::LINEAR);
        self.current = Some(Current {
            path,
            full: (fw, fh),
            img,
            small,
            tex,
        });
    }

    fn start_batch(&mut self, ctx: &egui::Context) {
        let jobs = self.model.batch_jobs();
        if jobs.is_empty() {
            return;
        }
        let batch = Batch {
            total: jobs.len(),
            done: Arc::new(AtomicUsize::new(0)),
            saved: Arc::new(AtomicUsize::new(0)),
            cancel: Arc::new(AtomicBool::new(false)),
            finished: Arc::new(AtomicBool::new(false)),
            errors: Arc::new(Mutex::new(vec![])),
        };
        let (done, saved, cancel, finished, errors) = (
            batch.done.clone(),
            batch.saved.clone(),
            batch.cancel.clone(),
            batch.finished.clone(),
            batch.errors.clone(),
        );
        let out_opts = OutputOptions {
            format: self.format,
            quality: self.quality,
            inset: self.inset,
        };
        let (opts, out, ctx) = (self.model.settings.opts(), self.output.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Err(e) = std::fs::create_dir_all(&out) {
                errors
                    .lock()
                    .unwrap()
                    .push(format!("{}: {e}", out.display()));
                finished.store(true, Ordering::SeqCst);
                return;
            }
            // Scans are large; cap parallelism to keep memory use reasonable.
            let threads = std::thread::available_parallelism()
                .map_or(2, |n| n.get())
                .min(4);
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            pool.install(|| {
                jobs.par_iter().for_each(|(path, rects)| {
                    if !cancel.load(Ordering::SeqCst) {
                        match process(path, rects.as_deref(), &opts, &out_opts, &out) {
                            Ok(n) => {
                                saved.fetch_add(n, Ordering::SeqCst);
                            }
                            Err(e) => errors
                                .lock()
                                .unwrap()
                                .push(format!("{}: {e:#}", path.display())),
                        }
                    }
                    done.fetch_add(1, Ordering::SeqCst);
                    ctx.request_repaint();
                });
            });
            finished.store(true, Ordering::SeqCst);
            ctx.request_repaint();
        });
        self.batch = Some(batch);
    }

    fn crop_preview(&mut self, ctx: &egui::Context, item: Item) -> Option<egui::TextureHandle> {
        let cur = self.current.as_ref()?;
        let s = cur.small.width() as f32 / cur.full.0 as f32;
        let r = item.rect.scaled(s);
        let key = format!(
            "{:?}|{}|{}",
            cur.path,
            self.inset,
            format_args!("{:?}", (r.center, r.u, r.width, r.height))
        );
        if self.crop_tex.as_ref().is_none_or(|(k, _)| *k != key) {
            let crop = extract(&cur.small, &r, self.inset * s);
            let color = egui::ColorImage::from_rgb(
                [crop.width() as usize, crop.height() as usize],
                crop.as_raw(),
            );
            self.crop_tex = Some((
                key,
                ctx.load_texture("crop", color, egui::TextureOptions::LINEAR),
            ));
        }
        self.crop_tex.as_ref().map(|(_, t)| t.clone())
    }
}

fn process(
    path: &Path,
    rects: Option<&[PhotoRect]>,
    opts: &DetectOptions,
    out_opts: &OutputOptions,
    out: &Path,
) -> anyhow::Result<usize> {
    let scan = Scan::open(path)?;
    let rects = match rects {
        Some(r) => r.to_vec(),
        None => detect(&scan.rgb8(), opts),
    };
    write_photos(&scan, path, &rects, out, out_opts)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_messages(&ctx);

        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            self.add_paths(&dropped);
        }

        // The model asks for a decode when the selected scan is not on screen yet.
        let effects = self.model.tick();
        if self.model.current() != self.current.as_ref().map(|c| &c.path) {
            self.current = None;
        }
        self.run_effects(&ctx, effects);

        egui::Panel::top("top").show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Add files…").clicked()
                    && let Some(f) = rfd::FileDialog::new()
                        .add_filter("Images", io::EXTS)
                        .pick_files()
                {
                    self.add_paths(&f);
                }
                if ui.button("Add folder…").clicked()
                    && let Some(f) = rfd::FileDialog::new().pick_folder()
                {
                    self.add_paths(&[f]);
                }
                if ui.button("Remove selected").clicked() {
                    self.model.remove_selected();
                    self.reset_view();
                }
                if ui.button("Clear").clicked() {
                    self.model.clear();
                    self.reset_view();
                }
                ui.separator();
                if ui.button("Analyze all").clicked() {
                    let effects = self.model.analyze_all();
                    self.run_effects(&ctx, effects);
                }
                ui.label("Tip: drop files onto the window.");
            });
        });

        egui::Panel::left("files")
            .default_size(260.0)
            .resizable(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Scans");
                    if ui.small_button("all").clicked() {
                        self.model.set_all_checked(true);
                    }
                    if ui.small_button("none").clicked() {
                        self.model.set_all_checked(false);
                    }
                });
                ui.separator();
                if self.model.entries.is_empty() {
                    ui.label("No scans yet. Add files or a folder.");
                }
                let mut clicked = None;
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (i, e) in self.model.entries.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut e.checked, "");
                            let name = e.path.file_name().and_then(|n| n.to_str()).unwrap_or("?");
                            let status = e.status();
                            let r = ui.selectable_label(
                                self.model.selected == Some(i),
                                format!("{name}   [{status}]"),
                            );
                            let r = match &e.state {
                                State::Failed(err) => r.on_hover_text(err),
                                _ => r.on_hover_text(e.path.display().to_string()),
                            };
                            if r.clicked() {
                                clicked = Some(i);
                            }
                        });
                    }
                });
                if let Some(i) = clicked
                    && self.model.selected != Some(i)
                {
                    self.select(Some(i));
                }
            });

        let mut changed = false;
        let mut reset = false;
        // Widening the panel makes the preview taller; stop before the Process button
        // would be pushed off the bottom.
        const SIDE_CHROME: f32 = 40.0;
        const SIDE_MIN: f32 = 280.0;
        let max_w = if self.preview_aspect > 0.0 {
            ((ui.available_height() - self.side_bottom_h - self.side_fixed_h) / self.preview_aspect
                + SIDE_CHROME)
                .max(SIDE_MIN)
        } else {
            f32::INFINITY
        };
        egui::Panel::right("settings")
            .default_size(280.0)
            .size_range(egui::Rangef::new(200.0, max_w))
            .resizable(true)
            .show(ui, |ui| {
                // Always visible: the Process button sits in a fixed strip below the scroll area.
                let strip = egui::Panel::bottom("process").show(ui, |ui| {
                    let n = self.model.entries.iter().filter(|e| e.checked).count();
                    let running = self
                        .batch
                        .as_ref()
                        .is_some_and(|b| !b.finished.load(Ordering::SeqCst));
                    let label = egui::RichText::new(format!("Process {n} checked scan(s)"))
                        .size(18.0)
                        .strong();
                    if ui
                        .add_enabled(
                            n > 0 && !running,
                            egui::Button::new(label)
                                .min_size(egui::vec2(ui.available_width(), PROCESS_BUTTON_H))
                                .fill(Color32::from_rgb(40, 110, 200)),
                        )
                        .clicked()
                    {
                        self.start_batch(&ctx);
                    }
                    if let Some(b) = &self.batch {
                        let done = b.done.load(Ordering::SeqCst);
                        ui.add(
                            egui::ProgressBar::new(done as f32 / b.total as f32)
                                .text(format!("{done}/{}", b.total)),
                        );
                        if running {
                            if ui.button("Cancel").clicked() {
                                b.cancel.store(true, Ordering::SeqCst);
                            }
                        } else {
                            ui.label(format!(
                                "Saved {} photo(s).",
                                b.saved.load(Ordering::SeqCst)
                            ));
                        }
                    }
                });
                self.side_bottom_h = strip.response.rect.height();
                let top = ui.cursor().top();
                let mut preview_h = 0.0;
                let mut preview_bottom = None;
                let view_h = ui.available_height();
                self.preview_aspect = 0.0;
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.heading("Detection");
                    changed |= ui
                        .add(
                            egui::Slider::new(&mut self.model.settings.threshold, 5..=120)
                                .text("threshold"),
                        )
                        .changed();
                    changed |= ui
                        .add(
                            egui::Slider::new(&mut self.model.settings.min_size, 0.02..=0.5)
                                .text("min size"),
                        )
                        .changed();
                    changed |= ui
                        .checkbox(
                            &mut self.model.settings.bg_auto,
                            "Background: auto from border",
                        )
                        .changed();
                    if !self.model.settings.bg_auto {
                        changed |= ui
                            .color_edit_button_srgb(&mut self.model.settings.bg)
                            .changed();
                    }
                    changed |= ui
                        .checkbox(
                            &mut self.model.settings.edges,
                            "Edges (light photos on light bed)",
                        )
                        .changed();
                    changed |= ui
                        .checkbox(&mut self.model.settings.split, "Split touching photos")
                        .changed();
                    changed |= ui
                        .checkbox(
                            &mut self.model.settings.refine,
                            "Refine edges (full resolution)",
                        )
                        .changed();
                    ui.add(egui::Slider::new(&mut self.inset, 0.0..=30.0).text("inset px"));
                    ui.small("Photos edited by hand keep their rectangles when settings change.");
                    ui.separator();

                    ui.heading("Photos in this scan");
                    if self.model.selected.is_some() {
                        let size = self.current.as_ref().map_or((1000, 1000), |c| c.full);
                        let sel = self.model.sel_rect;
                        let mut new_sel = None;
                        if let Some(entry) = self.model.selected_entry_mut() {
                            for (i, it) in entry.items.iter_mut().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut it.enabled, "");
                                    let t = format!(
                                        "{} – {:.0}×{:.0}, {:+.1}°",
                                        i + 1,
                                        it.rect.width,
                                        it.rect.height,
                                        it.rect.angle_deg()
                                    );
                                    if ui.selectable_label(sel == Some(i), t).clicked() {
                                        new_sel = Some(i);
                                    }
                                });
                            }
                        }
                        if new_sel.is_some() {
                            self.model.sel_rect = new_sel;
                        }
                        let has_sel = self.model.sel_rect.is_some();
                        let (mut add, mut delete, mut ccw, mut cw) = (false, false, false, false);
                        ui.horizontal(|ui| {
                            add = ui.button("Add rectangle").clicked();
                            delete = ui
                                .add_enabled(has_sel, egui::Button::new("Delete"))
                                .clicked();
                            reset |= ui.button("Re-detect").clicked();
                        });
                        ui.horizontal(|ui| {
                            ui.label("Rotate selected:");
                            ccw = ui
                                .add_enabled(has_sel, egui::Button::new("⟲ 90°"))
                                .clicked();
                            cw = ui
                                .add_enabled(has_sel, egui::Button::new("⟳ 90°"))
                                .clicked();
                        });
                        if add {
                            self.model.add_rect(size);
                        }
                        if delete {
                            self.model.delete_selected_rect();
                        }
                        if ccw {
                            self.model.rotate_selected(false);
                        }
                        if cw {
                            self.model.rotate_selected(true);
                        }
                        let item = self
                            .model
                            .sel_rect
                            .and_then(|i| self.model.selected_entry()?.items.get(i).copied());
                        if let Some(item) = item {
                            let mut a = item.rect.angle_deg();
                            if ui
                                .add(
                                    egui::DragValue::new(&mut a)
                                        .speed(0.1)
                                        .suffix("°")
                                        .range(-45.0..=45.0),
                                )
                                .changed()
                            {
                                self.model.set_selected_angle(a);
                            }
                            let item = self
                                .model
                                .sel_rect
                                .and_then(|i| self.model.selected_entry()?.items.get(i).copied())
                                .unwrap_or(item);
                            if let Some(tex) = self.crop_preview(&ctx, item) {
                                let w = ui.available_width();
                                let t = tex.size_vec2();
                                self.preview_aspect = (t.y / t.x).min(1.6);
                                // Never taller than the space left, so nothing below is pushed out.
                                let above = ui.cursor().top() - top;
                                let max_h =
                                    (view_h - above - self.side_below_h - 8.0).clamp(80.0, w * 1.6);
                                let r = ui
                                    .add(
                                        egui::Image::new(&tex)
                                            .fit_to_exact_size(Vec2::new(w, max_h)),
                                    )
                                    .rect;
                                preview_h = r.height();
                                preview_bottom = Some(r.bottom());
                            }
                        }
                    } else {
                        ui.label("Select a scan.");
                    }
                    ui.separator();

                    ui.heading("Output");
                    ui.label(self.output.display().to_string());
                    if ui.button("Choose folder…").clicked()
                        && let Some(f) = rfd::FileDialog::new().pick_folder()
                    {
                        self.output = f;
                    }
                    egui::ComboBox::from_label("format")
                        .selected_text(self.format.label())
                        .show_ui(ui, |ui| {
                            for f in Format::ALL {
                                ui.selectable_value(&mut self.format, f, f.label());
                            }
                        });
                    if matches!(self.format, Format::Jpg | Format::Same) {
                        ui.add(egui::Slider::new(&mut self.quality, 50..=100).text("quality"));
                    }
                    ui.separator();

                    if let Some(b) = &self.batch
                        && b.finished.load(Ordering::SeqCst)
                    {
                        for e in b.errors.lock().unwrap().iter() {
                            ui.colored_label(Color32::LIGHT_RED, e);
                        }
                    }
                    let bottom = ui.min_rect().bottom();
                    self.side_fixed_h = bottom - top - preview_h;
                    self.side_below_h = preview_bottom.map_or(0.0, |b| bottom - b);
                });
            });
        if reset {
            let effects = self.model.redetect_selected();
            self.run_effects(&ctx, effects);
        }
        if changed {
            let effects = self.model.settings_changed();
            self.run_effects(&ctx, effects);
        }

        egui::CentralPanel::default().show(ui, |ui| self.preview(ui));
    }
}

impl App {
    fn preview(&mut self, ui: &mut egui::Ui) {
        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let Some(cur) = &self.current else {
            let msg = match self.model.selected.map(|i| &self.model.entries[i].state) {
                Some(State::Failed(e)) => format!("Cannot open image: {e}"),
                Some(_) => "Loading…".to_string(),
                None => "Select a scan on the left.".to_string(),
            };
            painter.text(
                resp.rect.center(),
                egui::Align2::CENTER_CENTER,
                msg,
                egui::FontId::proportional(16.0),
                ui.visuals().text_color(),
            );
            return;
        };
        let (fw, fh) = (cur.full.0 as f32, cur.full.1 as f32);
        let area = resp.rect;
        let fit = (area.width() / fw).min(area.height() / fh);

        // Zoom around the cursor.
        if let Some(ptr) = resp.hover_pos() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                let nz = (self.zoom * (scroll * 0.004).exp()).clamp(0.2, 40.0);
                let f = nz / self.zoom;
                let center = area.center() + self.pan;
                self.pan += (ptr - center) * (1.0 - f);
                self.zoom = nz;
            }
        }
        let k = fit * self.zoom;
        let img_rect = Rect::from_center_size(area.center() + self.pan, Vec2::new(fw * k, fh * k));
        let to_screen =
            |p: (f32, f32)| Pos2::new(img_rect.min.x + p.0 * k, img_rect.min.y + p.1 * k);
        let to_img = |p: Pos2| ((p.x - img_rect.min.x) / k, (p.y - img_rect.min.y) / k);

        let painter = painter.with_clip_rect(area);
        painter.image(
            cur.tex.id(),
            img_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );

        let Some(si) = self.model.selected else {
            return;
        };

        // Interaction; hit testing and editing live in the (tested) model.
        let handle_r = 9.0;
        let tolerance = (handle_r + 3.0) / k;
        if resp.drag_started()
            && let Some(p) = resp.interact_pointer_pos()
        {
            self.drag = Some(match self.model.hit_test(to_img(p), tolerance) {
                Some(Hit::Move(i)) => Drag::Move(i),
                Some(Hit::Corner(i, c)) => Drag::Corner(i, c),
                None => Drag::Pan,
            });
            if let Some(Drag::Move(i) | Drag::Corner(i, _)) = &self.drag {
                self.model.sel_rect = Some(*i);
            }
        }
        if resp.dragged() {
            let delta = resp.drag_delta();
            let ptr = resp.interact_pointer_pos().map(to_img);
            match (&self.drag, ptr) {
                (Some(Drag::Pan), _) => self.pan += delta,
                (Some(Drag::Move(i)), _) => self.model.move_rect(*i, delta.x / k, delta.y / k),
                (Some(Drag::Corner(i, c)), Some(p)) => self.model.drag_corner(*i, *c, p),
                _ => {}
            }
        }
        if resp.drag_stopped() {
            self.drag = None;
        }
        if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            self.model.sel_rect = match self.model.hit_test(to_img(p), tolerance) {
                Some(Hit::Move(i) | Hit::Corner(i, _)) => Some(i),
                None => None,
            };
        }
        if resp.double_clicked() {
            self.zoom = 1.0;
            self.pan = Vec2::ZERO;
        }

        // Draw rectangles.
        for (i, it) in self.model.entries[si].items.iter().enumerate() {
            let color = if it.enabled {
                PALETTE[i % PALETTE.len()]
            } else {
                Color32::GRAY
            };
            let width = if self.model.sel_rect == Some(i) {
                3.0
            } else {
                2.0
            };
            let c = it.rect.corners().map(to_screen);
            painter.add(egui::Shape::closed_line(
                c.to_vec(),
                Stroke::new(width, color),
            ));
            let label = format!(
                "{}  {:+.1}°{}",
                i + 1,
                it.rect.angle_deg(),
                if it.rect.fill < 0.85 { "  ⚠" } else { "" }
            );
            let galley =
                painter.layout_no_wrap(label, egui::FontId::proportional(15.0), Color32::WHITE);
            let pos = c[0] + Vec2::new(4.0, 4.0);
            painter.rect_filled(
                Rect::from_min_size(pos, galley.size()).expand(2.0),
                3.0,
                color.gamma_multiply(0.85),
            );
            painter.galley(pos, galley, Color32::WHITE);
            // Arrow at the top edge of the *output* photo, so rotations are visible.
            let (ou, ov, _, oh) = it.rect.oriented();
            let top = to_screen((
                it.rect.center.0 - ov.0 * oh / 2.0,
                it.rect.center.1 - ov.1 * oh / 2.0,
            ));
            let (down, side) = (Vec2::new(ov.0, ov.1), Vec2::new(ou.0, ou.1));
            painter.add(egui::Shape::convex_polygon(
                vec![
                    top + down * 9.0,
                    top + down * 25.0 + side * 9.0,
                    top + down * 25.0 - side * 9.0,
                ],
                color,
                Stroke::new(1.0, Color32::WHITE),
            ));
            if self.model.sel_rect == Some(i) {
                for p in c {
                    let r = Rect::from_center_size(p, Vec2::splat(handle_r * 1.6));
                    painter.rect_filled(r, 2.0, Color32::WHITE);
                    painter.rect_stroke(r, 2.0, Stroke::new(1.5, color), StrokeKind::Middle);
                }
            }
        }
        if self.model.entries[si].items.is_empty() && self.model.entries[si].state == State::Done {
            painter.text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                "No photos found – try a lower threshold or set the background colour.",
                egui::FontId::proportional(16.0),
                Color32::YELLOW,
            );
        }
    }
}

/// Open the GUI, optionally with files/folders already added.
pub fn run(paths: Vec<PathBuf>) -> eframe::Result {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 800.0])
        .with_title("photo-splitter");
    if let Ok(icon) = image::load_from_memory(include_bytes!("../assets/icon.png")) {
        let icon = icon
            .resize(256, 256, image::imageops::FilterType::Lanczos3)
            .to_rgba8();
        viewport = viewport.with_icon(egui::IconData {
            width: icon.width(),
            height: icon.height(),
            rgba: icon.into_raw(),
        });
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "photo-splitter",
        options,
        Box::new(|_cc| {
            let mut app = App::new();
            app.add_paths(&paths);
            Ok(Box::new(app))
        }),
    )
}
