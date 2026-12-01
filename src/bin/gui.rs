use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use image::RgbImage;
use photo_splitter::detect::{DetectOptions, PhotoRect, detect};
use photo_splitter::extract::extract;
use photo_splitter::io::{self, Format};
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

#[derive(Clone, Copy)]
struct Item {
    rect: PhotoRect,
    enabled: bool,
}

#[derive(Clone, PartialEq)]
enum State {
    Pending,
    Busy,
    Done,
    Failed(String),
}

struct Entry {
    path: PathBuf,
    checked: bool,
    state: State,
    items: Vec<Item>,
    /// The user edited the rectangles; do not overwrite them automatically.
    manual: bool,
}

#[derive(Clone, PartialEq)]
struct Settings {
    threshold: u8,
    min_size: f32,
    bg_auto: bool,
    bg: [u8; 3],
}

impl Settings {
    fn opts(&self) -> DetectOptions {
        DetectOptions {
            threshold: self.threshold,
            min_size: self.min_size,
            background: (!self.bg_auto).then_some(self.bg),
            ..Default::default()
        }
    }
}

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

struct Current {
    path: PathBuf,
    full: (u32, u32),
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
    entries: Vec<Entry>,
    selected: Option<usize>,
    sel_rect: Option<usize>,
    settings: Settings,
    generation: u32,
    inset: f32,
    format: Format,
    quality: u8,
    output: PathBuf,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    current: Option<Current>,
    /// Scan whose decode is currently in flight.
    loading: Option<PathBuf>,
    crop_tex: Option<(String, egui::TextureHandle)>,
    zoom: f32,
    pan: Vec2,
    drag: Option<Drag>,
    batch: Option<Batch>,
}

impl App {
    fn new() -> Self {
        let (tx, rx) = channel();
        App {
            entries: Vec::new(),
            selected: None,
            sel_rect: None,
            settings: Settings {
                threshold: 28,
                min_size: 0.08,
                bg_auto: true,
                bg: [255, 255, 255],
            },
            generation: 0,
            inset: 3.0,
            format: Format::Jpg,
            quality: 95,
            output: std::env::current_dir().unwrap_or_default().join("out"),
            tx,
            rx,
            current: None,
            loading: None,
            crop_tex: None,
            zoom: 1.0,
            pan: Vec2::ZERO,
            drag: None,
            batch: None,
        }
    }

    fn add_paths(&mut self, paths: &[PathBuf]) {
        let Ok(files) = io::collect(paths) else {
            return;
        };
        for path in files {
            if !self.entries.iter().any(|e| e.path == path) {
                self.entries.push(Entry {
                    path,
                    checked: true,
                    state: State::Pending,
                    items: vec![],
                    manual: false,
                });
            }
        }
        if self.selected.is_none() && !self.entries.is_empty() {
            self.select(Some(0));
        }
    }

    fn select(&mut self, idx: Option<usize>) {
        self.selected = idx;
        self.sel_rect = None;
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
        self.crop_tex = None;
        self.drag = None;
    }

    fn spawn_load(&self, ctx: &egui::Context, path: PathBuf) {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let msg = match image::open(&path) {
                Ok(i) => Msg::Loaded {
                    path,
                    img: Arc::new(i.to_rgb8()),
                },
                Err(e) => Msg::Failed {
                    path,
                    err: e.to_string(),
                },
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    fn spawn_detect(&mut self, ctx: &egui::Context, idx: usize, img: Option<Arc<RgbImage>>) {
        let path = self.entries[idx].path.clone();
        self.entries[idx].state = State::Busy;
        let (tx, ctx, opts, generation) = (
            self.tx.clone(),
            ctx.clone(),
            self.settings.opts(),
            self.generation,
        );
        std::thread::spawn(move || {
            let img = match img {
                Some(i) => Ok(i),
                None => image::open(&path).map(|i| Arc::new(i.to_rgb8())),
            };
            let msg = match img {
                Ok(i) => Msg::Detected {
                    path,
                    generation,
                    rects: detect(&i, &opts),
                },
                Err(e) => Msg::Failed {
                    path,
                    err: e.to_string(),
                },
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    fn analyze_all(&mut self, ctx: &egui::Context) {
        let pending: Vec<usize> = (0..self.entries.len())
            .filter(|&i| self.entries[i].state == State::Pending)
            .collect();
        for i in pending {
            self.spawn_detect(ctx, i, None);
        }
    }

    fn settings_changed(&mut self, ctx: &egui::Context) {
        self.generation += 1;
        for e in &mut self.entries {
            if !e.manual {
                e.state = State::Pending;
                e.items.clear();
            }
        }
        if let Some(i) = self.selected
            && !self.entries[i].manual {
                self.spawn_detect(ctx, i, None);
            }
        self.sel_rect = None;
    }

    fn handle_messages(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Loaded { path, img } => {
                    if self.loading.as_ref() == Some(&path) {
                        self.loading = None;
                    }
                    if self.selected.map(|i| &self.entries[i].path) != Some(&path) {
                        continue;
                    }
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
                        small,
                        tex,
                    });
                    let i = self.selected.unwrap();
                    if self.entries[i].state == State::Pending {
                        self.spawn_detect(ctx, i, Some(img));
                    }
                }
                Msg::Detected {
                    path,
                    generation,
                    rects,
                } => {
                    let Some(e) = self.entries.iter_mut().find(|e| e.path == path) else {
                        continue;
                    };
                    if e.manual || generation != self.generation {
                        if e.state == State::Busy {
                            e.state = State::Pending;
                        }
                        continue;
                    }
                    e.items = rects
                        .into_iter()
                        .map(|rect| Item {
                            rect,
                            enabled: true,
                        })
                        .collect();
                    e.state = State::Done;
                }
                Msg::Failed { path, err } => {
                    if self.loading.as_ref() == Some(&path) {
                        self.loading = None;
                    }
                    if let Some(e) = self.entries.iter_mut().find(|e| e.path == path) {
                        e.state = State::Failed(err);
                    }
                }
            }
        }
    }

    fn start_batch(&mut self, ctx: &egui::Context) {
        let jobs: Vec<(PathBuf, Option<Vec<PhotoRect>>)> = self
            .entries
            .iter()
            .filter(|e| e.checked)
            .map(|e| {
                let rects = (e.state == State::Done).then(|| {
                    e.items
                        .iter()
                        .filter(|i| i.enabled)
                        .map(|i| i.rect)
                        .collect()
                });
                (e.path.clone(), rects)
            })
            .collect();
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
        let (opts, inset, fmt, quality, out, ctx) = (
            self.settings.opts(),
            self.inset,
            self.format,
            self.quality,
            self.output.clone(),
            ctx.clone(),
        );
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
                        match process(path, rects.as_deref(), &opts, inset, fmt, quality, &out) {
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
    inset: f32,
    fmt: Format,
    quality: u8,
    out: &Path,
) -> anyhow::Result<usize> {
    let img = image::open(path)?.to_rgb8();
    let rects = match rects {
        Some(r) => r.to_vec(),
        None => detect(&img, opts),
    };
    for (i, r) in rects.iter().enumerate() {
        let crop = extract(&img, r, inset);
        io::save(
            &crop,
            &out.join(io::output_name(path, i + 1, fmt)),
            fmt,
            quality,
        )?;
    }
    Ok(rects.len())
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

        // Load the selected scan if it is not loaded yet.
        if let Some(i) = self.selected {
            let path = self.entries[i].path.clone();
            if self.current.as_ref().is_none_or(|c| c.path != path)
                && !matches!(self.entries[i].state, State::Failed(_))
            {
                self.current = None;
                // One decode per scan: `loading` stops us respawning every frame.
                if self.loading.as_ref() != Some(&path) {
                    self.loading = Some(path.clone());
                    self.spawn_load(&ctx, path);
                }
            }
        }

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
                    && let Some(f) = rfd::FileDialog::new().pick_folder() {
                        self.add_paths(&[f]);
                    }
                if ui.button("Remove selected").clicked()
                    && let Some(i) = self.selected {
                        self.entries.remove(i);
                        self.current = None;
                        self.select(if self.entries.is_empty() {
                            None
                        } else {
                            Some(i.min(self.entries.len() - 1))
                        });
                    }
                if ui.button("Clear").clicked() {
                    self.entries.clear();
                    self.current = None;
                    self.select(None);
                }
                ui.separator();
                if ui.button("Analyze all").clicked() {
                    self.analyze_all(&ctx);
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
                        self.entries.iter_mut().for_each(|e| e.checked = true);
                    }
                    if ui.small_button("none").clicked() {
                        self.entries.iter_mut().for_each(|e| e.checked = false);
                    }
                });
                ui.separator();
                if self.entries.is_empty() {
                    ui.label("No scans yet. Add files or a folder.");
                }
                let mut clicked = None;
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (i, e) in self.entries.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut e.checked, "");
                            let name = e.path.file_name().and_then(|n| n.to_str()).unwrap_or("?");
                            let status = match &e.state {
                                State::Pending => "–".to_string(),
                                State::Busy => "…".to_string(),
                                State::Done => {
                                    let n = e.items.len();
                                    let warn = e.items.iter().any(|i| i.rect.fill < 0.85);
                                    format!("{n}{}", if warn { " ⚠" } else { "" })
                                }
                                State::Failed(_) => "error".to_string(),
                            };
                            let r = ui.selectable_label(
                                self.selected == Some(i),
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
                    && self.selected != Some(i) {
                        self.select(Some(i));
                    }
            });

        let mut changed = false;
        let mut reset = false;
        egui::Panel::right("settings")
            .default_size(280.0)
            .resizable(true)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.heading("Detection");
                    changed |= ui
                        .add(
                            egui::Slider::new(&mut self.settings.threshold, 5..=120)
                                .text("threshold"),
                        )
                        .changed();
                    changed |= ui
                        .add(
                            egui::Slider::new(&mut self.settings.min_size, 0.02..=0.5)
                                .text("min size"),
                        )
                        .changed();
                    changed |= ui
                        .checkbox(&mut self.settings.bg_auto, "Background: auto from border")
                        .changed();
                    if !self.settings.bg_auto {
                        changed |= ui.color_edit_button_srgb(&mut self.settings.bg).changed();
                    }
                    ui.add(egui::Slider::new(&mut self.inset, 0.0..=30.0).text("inset px"));
                    ui.small("Photos edited by hand keep their rectangles when settings change.");
                    ui.separator();

                    ui.heading("Photos in this scan");
                    if let Some(si) = self.selected {
                        let mut remove = None;
                        let (fw, fh) = self.current.as_ref().map_or((1000, 1000), |c| c.full);
                        let entry = &mut self.entries[si];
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
                                if ui.selectable_label(self.sel_rect == Some(i), t).clicked() {
                                    self.sel_rect = Some(i);
                                }
                            });
                        }
                        ui.horizontal(|ui| {
                            if ui.button("Add rectangle").clicked() {
                                let (w, h) = (fw as f32 * 0.3, fh as f32 * 0.3);
                                entry.items.push(Item {
                                    rect: PhotoRect::new(
                                        (fw as f32 / 2.0, fh as f32 / 2.0),
                                        w,
                                        h,
                                        0.0,
                                    ),
                                    enabled: true,
                                });
                                entry.manual = true;
                                entry.state = State::Done;
                                self.sel_rect = Some(entry.items.len() - 1);
                            }
                            if ui.button("Delete").clicked() {
                                remove = self.sel_rect;
                            }
                            if ui.button("Re-detect").clicked() {
                                reset = true;
                            }
                        });
                        if let Some(i) = remove.filter(|&i| i < entry.items.len()) {
                            entry.items.remove(i);
                            entry.manual = true;
                            self.sel_rect = None;
                        }
                        if let Some(i) = self.sel_rect.filter(|&i| i < entry.items.len()) {
                            let mut a = entry.items[i].rect.angle_deg();
                            if ui
                                .add(
                                    egui::DragValue::new(&mut a)
                                        .speed(0.1)
                                        .suffix("°")
                                        .range(-45.0..=45.0),
                                )
                                .changed()
                            {
                                entry.items[i].rect.set_angle_deg(a);
                                entry.manual = true;
                            }
                            let it = entry.items[i];
                            if let Some(tex) = self.crop_preview(&ctx, it) {
                                ui.add(
                                    egui::Image::new(&tex)
                                        .max_size(Vec2::new(ui.available_width(), 260.0))
                                        .maintain_aspect_ratio(true),
                                );
                            }
                        }
                    } else {
                        ui.label("Select a scan.");
                    }
                    ui.separator();

                    ui.heading("Output");
                    ui.label(self.output.display().to_string());
                    if ui.button("Choose folder…").clicked()
                        && let Some(f) = rfd::FileDialog::new().pick_folder() {
                            self.output = f;
                        }
                    egui::ComboBox::from_label("format")
                        .selected_text(self.format.ext())
                        .show_ui(ui, |ui| {
                            for f in Format::ALL {
                                ui.selectable_value(&mut self.format, f, f.ext());
                            }
                        });
                    if self.format == Format::Jpg {
                        ui.add(egui::Slider::new(&mut self.quality, 50..=100).text("quality"));
                    }
                    ui.separator();

                    let n = self.entries.iter().filter(|e| e.checked).count();
                    let running = self
                        .batch
                        .as_ref()
                        .is_some_and(|b| !b.finished.load(Ordering::SeqCst));
                    if ui
                        .add_enabled(
                            n > 0 && !running,
                            egui::Button::new(format!("Process {n} checked scan(s)")),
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
                            for e in b.errors.lock().unwrap().iter() {
                                ui.colored_label(Color32::LIGHT_RED, e);
                            }
                        }
                    }
                });
            });
        if reset
            && let Some(i) = self.selected {
                self.entries[i].manual = false;
                self.entries[i].items.clear();
                self.sel_rect = None;
                self.spawn_detect(&ctx, i, None);
            }
        if changed {
            self.settings_changed(&ctx);
        }

        egui::CentralPanel::default().show(ui, |ui| self.preview(ui));
    }
}

impl App {
    fn preview(&mut self, ui: &mut egui::Ui) {
        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let Some(cur) = &self.current else {
            let msg = match self.selected.map(|i| &self.entries[i].state) {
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

        let Some(si) = self.selected else { return };
        let sel_rect = self.sel_rect;

        // Interaction.
        let handle_r = 9.0;
        let hit = |items: &[Item], p: Pos2| -> Option<Drag> {
            if let Some(i) = sel_rect.filter(|&i| i < items.len()) {
                for (c, corner) in items[i].rect.corners().iter().enumerate() {
                    if to_screen(*corner).distance(p) <= handle_r + 3.0 {
                        return Some(Drag::Corner(i, c));
                    }
                }
            }
            (0..items.len())
                .rev()
                .find(|&i| items[i].rect.contains(to_img(p)))
                .map(Drag::Move)
        };
        if resp.drag_started()
            && let Some(p) = resp.interact_pointer_pos() {
                let h = hit(&self.entries[si].items, p);
                self.drag = Some(h.unwrap_or(Drag::Pan));
                if let Some(Drag::Move(i) | Drag::Corner(i, _)) = &self.drag {
                    self.sel_rect = Some(*i);
                }
            }
        if resp.dragged() {
            let delta = resp.drag_delta();
            let ptr = resp.interact_pointer_pos().map(to_img);
            let entry = &mut self.entries[si];
            match (&self.drag, ptr) {
                (Some(Drag::Pan), _) => self.pan += delta,
                (Some(Drag::Move(i)), _) if *i < entry.items.len() => {
                    let r = &mut entry.items[*i].rect;
                    r.center = (r.center.0 + delta.x / k, r.center.1 + delta.y / k);
                    entry.manual = true;
                }
                (Some(Drag::Corner(i, c)), Some(p)) if *i < entry.items.len() => {
                    let r = &mut entry.items[*i].rect;
                    let (sx, sy) = [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)][*c];
                    let (lx, ly) = r.to_local(p);
                    let (ox, oy) = (-sx * r.width / 2.0, -sy * r.height / 2.0);
                    let (nw, nh) = ((lx - ox).abs().max(8.0), (ly - oy).abs().max(8.0));
                    // New centre: midpoint between fixed corner and dragged corner.
                    let cx = ox + sx * nw / 2.0;
                    let cy = oy + sy * nh / 2.0;
                    r.center = (
                        r.center.0 + r.u.0 * cx + r.v.0 * cy,
                        r.center.1 + r.u.1 * cx + r.v.1 * cy,
                    );
                    r.width = nw;
                    r.height = nh;
                    entry.manual = true;
                }
                _ => {}
            }
        }
        if resp.drag_stopped() {
            self.drag = None;
        }
        if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos() {
                self.sel_rect = match hit(&self.entries[si].items, p) {
                    Some(Drag::Move(i) | Drag::Corner(i, _)) => Some(i),
                    _ => None,
                };
            }
        if resp.double_clicked() {
            self.zoom = 1.0;
            self.pan = Vec2::ZERO;
        }

        // Draw rectangles.
        for (i, it) in self.entries[si].items.iter().enumerate() {
            let color = if it.enabled {
                PALETTE[i % PALETTE.len()]
            } else {
                Color32::GRAY
            };
            let width = if self.sel_rect == Some(i) { 3.0 } else { 2.0 };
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
            if self.sel_rect == Some(i) {
                for p in c {
                    let r = Rect::from_center_size(p, Vec2::splat(handle_r * 1.6));
                    painter.rect_filled(r, 2.0, Color32::WHITE);
                    painter.rect_stroke(r, 2.0, Stroke::new(1.5, color), StrokeKind::Middle);
                }
            }
        }
        if self.entries[si].items.is_empty() && self.entries[si].state == State::Done {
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

fn main() -> eframe::Result {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 800.0])
        .with_title("photo-splitter");
    if let Ok(icon) = image::load_from_memory(include_bytes!("../../assets/icon.png")) {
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
            // Files/folders given on the command line are opened right away.
            let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
            app.add_paths(&args);
            Ok(Box::new(app))
        }),
    )
}
