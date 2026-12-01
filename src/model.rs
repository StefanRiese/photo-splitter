//! GUI state and logic without any UI or threading, so it can be unit tested.
//!
//! The GUI feeds user actions and worker results in and executes the returned [`Effect`]s
//! (start decoding a scan, start detection). Nothing here touches the file system.

use crate::detect::{DetectOptions, PhotoRect};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug)]
pub struct Item {
    pub rect: PhotoRect,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Pending,
    /// Detection is running.
    Busy,
    Done,
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub checked: bool,
    pub state: State,
    pub items: Vec<Item>,
    /// The user edited the rectangles; they are never overwritten automatically.
    pub manual: bool,
}

impl Entry {
    fn new(path: PathBuf) -> Self {
        Entry {
            path,
            checked: true,
            state: State::Pending,
            items: vec![],
            manual: false,
        }
    }

    /// Short status for the file list: photo count, `⚠` for suspicious rectangles.
    pub fn status(&self) -> String {
        match &self.state {
            State::Pending => "–".into(),
            State::Busy => "…".into(),
            State::Done => {
                let warn = self.items.iter().any(|i| i.rect.fill < 0.85);
                format!("{}{}", self.items.len(), if warn { " ⚠" } else { "" })
            }
            State::Failed(_) => "error".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub threshold: u8,
    pub min_size: f32,
    pub bg_auto: bool,
    pub bg: [u8; 3],
    /// Use brightness edges (light photos on a light bed).
    pub edges: bool,
    /// Separate touching photos.
    pub split: bool,
    /// Refine rectangles on the full-resolution scan.
    pub refine: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let d = DetectOptions::default();
        Settings {
            threshold: d.threshold,
            min_size: d.min_size,
            bg_auto: true,
            bg: [255, 255, 255],
            edges: d.edges,
            split: d.split,
            refine: d.refine,
        }
    }
}

impl Settings {
    pub fn opts(&self) -> DetectOptions {
        DetectOptions {
            threshold: self.threshold,
            min_size: self.min_size,
            background: (!self.bg_auto).then_some(self.bg),
            edges: self.edges,
            split: self.split,
            refine: self.refine,
            ..Default::default()
        }
    }
}

/// Work the GUI has to start.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Decode this scan for display.
    Load(PathBuf),
    /// Run detection on this scan (the GUI reuses the decoded image if it has it).
    Detect(PathBuf),
}

/// Results coming back from worker threads.
#[derive(Clone, Debug)]
pub enum Event {
    Loaded {
        path: PathBuf,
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Move(usize),
    /// Rectangle index and corner (0 = top-left, clockwise).
    Corner(usize, usize),
}

#[derive(Default)]
pub struct Model {
    pub entries: Vec<Entry>,
    pub selected: Option<usize>,
    pub sel_rect: Option<usize>,
    pub settings: Settings,
    /// Bumped whenever results of running detections become stale.
    pub generation: u32,
    /// Scan whose decode is in flight.
    loading: Option<PathBuf>,
    /// Scan that is decoded and on screen.
    current: Option<PathBuf>,
}

impl Model {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        self.selected.and_then(|i| self.entries.get(i))
    }

    pub fn selected_entry_mut(&mut self) -> Option<&mut Entry> {
        self.selected.and_then(|i| self.entries.get_mut(i))
    }

    /// Scan that is currently loaded for display, if any.
    pub fn current(&self) -> Option<&PathBuf> {
        self.current.as_ref()
    }

    // ------------------------------------------------------------------ file list

    /// Add scans (duplicates are skipped). The first scan added becomes the selection.
    pub fn add_files(&mut self, files: Vec<PathBuf>) {
        for path in files {
            if !self.entries.iter().any(|e| e.path == path) {
                self.entries.push(Entry::new(path));
            }
        }
        if self.selected.is_none() && !self.entries.is_empty() {
            self.select(Some(0));
        }
    }

    pub fn select(&mut self, idx: Option<usize>) {
        self.selected = idx.filter(|&i| i < self.entries.len());
        self.sel_rect = None;
    }

    pub fn remove_selected(&mut self) {
        if let Some(i) = self.selected.filter(|&i| i < self.entries.len()) {
            self.entries.remove(i);
            self.select(if self.entries.is_empty() {
                None
            } else {
                Some(i.min(self.entries.len() - 1))
            });
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.select(None);
    }

    pub fn set_all_checked(&mut self, checked: bool) {
        self.entries.iter_mut().for_each(|e| e.checked = checked);
    }

    // ------------------------------------------------------------------ loading / detection

    /// Call every frame. Returns a decode request when the selected scan is not on screen and
    /// no decode for it is running yet; at most one request per scan.
    pub fn tick(&mut self) -> Vec<Effect> {
        let Some((path, failed)) = self
            .selected_entry()
            .map(|e| (e.path.clone(), matches!(e.state, State::Failed(_))))
        else {
            self.current = None;
            return vec![];
        };
        if self.current.as_ref() == Some(&path) {
            return vec![];
        }
        self.current = None; // whatever is on screen belongs to another scan
        if failed || self.loading.as_ref() == Some(&path) {
            return vec![];
        }
        self.loading = Some(path.clone());
        vec![Effect::Load(path)]
    }

    pub fn on_event(&mut self, ev: Event) -> Vec<Effect> {
        match ev {
            Event::Loaded { path } => {
                if self.loading.as_ref() == Some(&path) {
                    self.loading = None;
                }
                if self.selected_entry().map(|e| &e.path) != Some(&path) {
                    return vec![]; // user moved on
                }
                self.current = Some(path.clone());
                let e = self.selected_entry_mut().unwrap();
                if e.state == State::Pending {
                    e.state = State::Busy;
                    return vec![Effect::Detect(path)];
                }
                vec![]
            }
            Event::Detected {
                path,
                generation,
                rects,
            } => {
                if let Some(e) = self.entries.iter_mut().find(|e| e.path == path) {
                    // Results of an outdated run, or for rectangles the user edited, are dropped.
                    if !e.manual && generation == self.generation {
                        e.items = rects
                            .into_iter()
                            .map(|rect| Item {
                                rect,
                                enabled: true,
                            })
                            .collect();
                        e.state = State::Done;
                    }
                }
                vec![]
            }
            Event::Failed { path, err } => {
                if self.loading.as_ref() == Some(&path) {
                    self.loading = None;
                }
                if let Some(e) = self.entries.iter_mut().find(|e| e.path == path) {
                    e.state = State::Failed(err);
                }
                vec![]
            }
        }
    }

    fn start_detect(&mut self, idx: usize) -> Effect {
        self.entries[idx].state = State::Busy;
        Effect::Detect(self.entries[idx].path.clone())
    }

    /// Detect all scans that have not been analysed yet.
    pub fn analyze_all(&mut self) -> Vec<Effect> {
        let pending: Vec<usize> = (0..self.entries.len())
            .filter(|&i| self.entries[i].state == State::Pending)
            .collect();
        pending.into_iter().map(|i| self.start_detect(i)).collect()
    }

    /// Detection settings changed: drop automatic results, re-run for the selected scan.
    pub fn settings_changed(&mut self) -> Vec<Effect> {
        self.generation += 1;
        for e in self.entries.iter_mut().filter(|e| !e.manual) {
            e.state = State::Pending;
            e.items.clear();
        }
        self.sel_rect = None;
        match self.selected {
            Some(i) if !self.entries[i].manual => vec![self.start_detect(i)],
            _ => vec![],
        }
    }

    /// Throw away manual edits of the selected scan and detect again.
    pub fn redetect_selected(&mut self) -> Vec<Effect> {
        let Some(i) = self.selected.filter(|&i| i < self.entries.len()) else {
            return vec![];
        };
        self.entries[i].manual = false;
        self.entries[i].items.clear();
        self.sel_rect = None;
        vec![self.start_detect(i)]
    }

    /// Checked scans for a batch run: analysed ones carry their (possibly edited) enabled
    /// rectangles, the others are detected by the worker.
    pub fn batch_jobs(&self) -> Vec<(PathBuf, Option<Vec<PhotoRect>>)> {
        self.entries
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
            .collect()
    }

    // ------------------------------------------------------------------ rectangle editing

    fn selected_items(&mut self) -> Option<&mut Entry> {
        self.selected_entry_mut()
    }

    /// Add a rectangle covering 30% of an image of `size` and select it.
    pub fn add_rect(&mut self, size: (u32, u32)) {
        let (w, h) = (size.0 as f32, size.1 as f32);
        let Some(e) = self.selected_items() else {
            return;
        };
        e.items.push(Item {
            rect: PhotoRect::new((w / 2.0, h / 2.0), w * 0.3, h * 0.3, 0.0),
            enabled: true,
        });
        e.manual = true;
        e.state = State::Done;
        self.sel_rect = Some(self.selected_entry().unwrap().items.len() - 1);
    }

    pub fn delete_selected_rect(&mut self) {
        let Some(r) = self.sel_rect else { return };
        let Some(e) = self.selected_items() else {
            return;
        };
        if r < e.items.len() {
            e.items.remove(r);
            e.manual = true;
        }
        self.sel_rect = None;
    }

    fn with_selected_rect(&mut self, f: impl FnOnce(&mut PhotoRect)) {
        let Some(r) = self.sel_rect else { return };
        let Some(e) = self.selected_items() else {
            return;
        };
        if let Some(it) = e.items.get_mut(r) {
            f(&mut it.rect);
            e.manual = true;
        }
    }

    pub fn rotate_selected(&mut self, clockwise: bool) {
        self.with_selected_rect(|r| {
            if clockwise {
                r.rotate_cw()
            } else {
                r.rotate_ccw()
            }
        });
    }

    pub fn set_selected_angle(&mut self, deg: f32) {
        self.with_selected_rect(|r| r.set_angle_deg(deg));
    }

    pub fn hit_test(&self, p: (f32, f32), tolerance: f32) -> Option<Hit> {
        hit_test(&self.selected_entry()?.items, self.sel_rect, p, tolerance)
    }

    pub fn move_rect(&mut self, idx: usize, dx: f32, dy: f32) {
        if let Some(e) = self.selected_items()
            && let Some(it) = e.items.get_mut(idx)
        {
            it.rect.center = (it.rect.center.0 + dx, it.rect.center.1 + dy);
            e.manual = true;
        }
    }

    pub fn drag_corner(&mut self, idx: usize, corner: usize, p: (f32, f32)) {
        if let Some(e) = self.selected_items()
            && let Some(it) = e.items.get_mut(idx)
        {
            drag_corner(&mut it.rect, corner, p);
            e.manual = true;
        }
    }
}

const CORNER_SIGNS: [(f32, f32); 4] = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];

/// What is under `p` (image coordinates): a corner handle of the selected rectangle first,
/// then the topmost rectangle body.
pub fn hit_test(
    items: &[Item],
    selected: Option<usize>,
    p: (f32, f32),
    tolerance: f32,
) -> Option<Hit> {
    if let Some(i) = selected.filter(|&i| i < items.len()) {
        for (c, corner) in items[i].rect.corners().iter().enumerate() {
            if (corner.0 - p.0).hypot(corner.1 - p.1) <= tolerance {
                return Some(Hit::Corner(i, c));
            }
        }
    }
    (0..items.len())
        .rev()
        .find(|&i| items[i].rect.contains(p))
        .map(Hit::Move)
}

/// Resize by dragging `corner` to `p`; the opposite corner stays where it is.
pub fn drag_corner(r: &mut PhotoRect, corner: usize, p: (f32, f32)) {
    const MIN: f32 = 8.0;
    let (sx, sy) = CORNER_SIGNS[corner % 4];
    let (lx, ly) = r.to_local(p);
    let (ox, oy) = (-sx * r.width / 2.0, -sy * r.height / 2.0);
    let (nw, nh) = ((lx - ox).abs().max(MIN), (ly - oy).abs().max(MIN));
    let (cx, cy) = (ox + sx * nw / 2.0, oy + sy * nh / 2.0);
    r.center = (
        r.center.0 + r.u.0 * cx + r.v.0 * cy,
        r.center.1 + r.u.1 * cx + r.v.1 * cy,
    );
    r.width = nw;
    r.height = nh;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    fn model(names: &[&str]) -> Model {
        let mut m = Model::new();
        m.add_files(names.iter().map(|n| p(n)).collect());
        m
    }

    fn rect() -> PhotoRect {
        PhotoRect::new((100.0, 100.0), 80.0, 60.0, 10.0)
    }

    // ---- loading (the endless-loading bug lived here)

    #[test]
    fn requests_one_decode_per_scan_not_one_per_frame() {
        let mut m = model(&["a.png"]);
        assert_eq!(m.tick(), vec![Effect::Load(p("a.png"))]);
        for _ in 0..100 {
            assert!(m.tick().is_empty(), "decode already running");
        }
    }

    #[test]
    fn busy_or_done_scans_are_still_loaded() {
        for state in [State::Busy, State::Done, State::Pending] {
            let mut m = model(&["a.png"]);
            m.entries[0].state = state.clone();
            assert_eq!(m.tick(), vec![Effect::Load(p("a.png"))], "state {state:?}");
        }
    }

    #[test]
    fn loaded_scan_triggers_detection_once() {
        let mut m = model(&["a.png"]);
        m.tick();
        assert_eq!(
            m.on_event(Event::Loaded { path: p("a.png") }),
            vec![Effect::Detect(p("a.png"))]
        );
        assert_eq!(m.entries[0].state, State::Busy);
        assert_eq!(m.current(), Some(&p("a.png")));
        assert!(m.tick().is_empty());
    }

    #[test]
    fn loaded_scan_that_is_already_analysed_is_not_detected_again() {
        let mut m = model(&["a.png"]);
        m.entries[0].state = State::Done;
        m.tick();
        assert!(m.on_event(Event::Loaded { path: p("a.png") }).is_empty());
    }

    #[test]
    fn load_for_a_scan_the_user_left_is_ignored() {
        let mut m = model(&["a.png", "b.png"]);
        m.tick(); // loads a
        m.select(Some(1));
        assert!(m.on_event(Event::Loaded { path: p("a.png") }).is_empty());
        assert_eq!(m.current(), None);
        assert_eq!(m.entries[0].state, State::Pending);
        // b is requested next, a's late result did not block it
        assert_eq!(m.tick(), vec![Effect::Load(p("b.png"))]);
    }

    #[test]
    fn switching_back_and_forth_requests_each_switch() {
        let mut m = model(&["a.png", "b.png"]);
        m.tick();
        m.on_event(Event::Loaded { path: p("a.png") });
        m.select(Some(1));
        assert_eq!(m.tick(), vec![Effect::Load(p("b.png"))]);
        m.on_event(Event::Loaded { path: p("b.png") });
        m.select(Some(0));
        assert_eq!(m.tick(), vec![Effect::Load(p("a.png"))]);
    }

    #[test]
    fn failed_scan_is_not_retried_every_frame() {
        let mut m = model(&["a.png"]);
        m.tick();
        m.on_event(Event::Failed {
            path: p("a.png"),
            err: "broken".into(),
        });
        assert_eq!(m.entries[0].state, State::Failed("broken".into()));
        assert!(m.tick().is_empty());
        assert_eq!(m.entries[0].status(), "error");
    }

    // ---- detection results

    fn detected(m: &mut Model, path: &str, generation: u32, n: usize) {
        let rects = (0..n)
            .map(|i| PhotoRect::new((50.0 + i as f32 * 200.0, 50.0), 100.0, 80.0, 0.0))
            .collect();
        m.on_event(Event::Detected {
            path: p(path),
            generation,
            rects,
        });
    }

    #[test]
    fn detection_result_fills_entry() {
        let mut m = model(&["a.png"]);
        detected(&mut m, "a.png", 0, 3);
        assert_eq!(m.entries[0].state, State::Done);
        assert_eq!(m.entries[0].items.len(), 3);
        assert!(m.entries[0].items.iter().all(|i| i.enabled));
        assert_eq!(m.entries[0].status(), "3");
    }

    #[test]
    fn stale_detection_results_are_dropped() {
        let mut m = model(&["a.png"]);
        m.settings_changed();
        detected(&mut m, "a.png", 0, 3); // belongs to the old settings
        assert_eq!(m.entries[0].state, State::Busy);
        assert!(m.entries[0].items.is_empty());
        detected(&mut m, "a.png", 1, 2);
        assert_eq!(m.entries[0].items.len(), 2);
    }

    #[test]
    fn manual_edits_are_never_overwritten() {
        let mut m = model(&["a.png"]);
        detected(&mut m, "a.png", 0, 1);
        m.select(Some(0));
        m.add_rect((1000, 800));
        detected(&mut m, "a.png", 0, 5);
        assert_eq!(m.entries[0].items.len(), 2);
    }

    #[test]
    fn suspicious_rectangles_show_a_warning() {
        let mut m = model(&["a.png"]);
        detected(&mut m, "a.png", 0, 1);
        m.entries[0].items[0].rect.fill = 0.6;
        assert_eq!(m.entries[0].status(), "1 ⚠");
    }

    // ---- settings / analyse / redetect

    #[test]
    fn settings_change_resets_automatic_results_and_redetects_selection() {
        let mut m = model(&["a.png", "b.png", "c.png"]);
        for n in ["a.png", "b.png", "c.png"] {
            detected(&mut m, n, 0, 1);
        }
        m.entries[2].manual = true; // c was edited
        let effects = m.settings_changed();
        assert_eq!(effects, vec![Effect::Detect(p("a.png"))]); // a is selected
        assert_eq!(m.generation, 1);
        assert_eq!(m.entries[0].state, State::Busy);
        assert_eq!(m.entries[1].state, State::Pending);
        assert!(m.entries[1].items.is_empty());
        assert_eq!(
            m.entries[2].state,
            State::Done,
            "manual entry keeps its rectangles"
        );
        assert_eq!(m.entries[2].items.len(), 1);
    }

    #[test]
    fn settings_change_with_manual_selection_starts_nothing() {
        let mut m = model(&["a.png"]);
        m.add_rect((100, 100));
        assert!(m.settings_changed().is_empty());
    }

    #[test]
    fn analyze_all_only_touches_pending_scans() {
        let mut m = model(&["a.png", "b.png", "c.png"]);
        m.entries[1].state = State::Done;
        m.entries[2].state = State::Busy;
        assert_eq!(m.analyze_all(), vec![Effect::Detect(p("a.png"))]);
        assert_eq!(m.entries[0].state, State::Busy);
        assert!(m.analyze_all().is_empty());
    }

    #[test]
    fn redetect_discards_manual_edits() {
        let mut m = model(&["a.png"]);
        m.add_rect((100, 100));
        assert_eq!(m.redetect_selected(), vec![Effect::Detect(p("a.png"))]);
        assert!(!m.entries[0].manual);
        assert!(m.entries[0].items.is_empty());
        assert_eq!(m.sel_rect, None);
    }

    #[test]
    fn settings_build_detect_options() {
        let mut s = Settings::default();
        assert_eq!(s.opts().background, None);
        s.bg_auto = false;
        s.bg = [1, 2, 3];
        s.threshold = 50;
        s.split = false;
        let o = s.opts();
        assert_eq!((o.background, o.threshold), (Some([1, 2, 3]), 50));
        assert!(o.edges && o.refine && !o.split);
    }

    // ---- file list

    #[test]
    fn adding_files_skips_duplicates_and_selects_first() {
        let mut m = Model::new();
        assert_eq!(m.selected, None);
        m.add_files(vec![p("a.png"), p("b.png"), p("a.png")]);
        m.add_files(vec![p("b.png"), p("c.png")]);
        assert_eq!(m.entries.len(), 3);
        assert_eq!(m.selected, Some(0));
        assert!(
            m.entries
                .iter()
                .all(|e| e.checked && e.state == State::Pending)
        );
    }

    #[test]
    fn removing_keeps_a_sensible_selection() {
        let mut m = model(&["a", "b", "c"]);
        m.select(Some(2));
        m.remove_selected();
        assert_eq!(m.selected, Some(1));
        m.select(Some(0));
        m.remove_selected();
        assert_eq!((m.selected, m.entries.len()), (Some(0), 1));
        m.remove_selected();
        assert_eq!(m.selected, None);
        m.remove_selected(); // nothing selected: no panic
        assert!(m.tick().is_empty());
    }

    #[test]
    fn clear_and_select_out_of_range() {
        let mut m = model(&["a", "b"]);
        m.select(Some(9));
        assert_eq!(m.selected, None);
        m.clear();
        assert!(m.entries.is_empty() && m.selected.is_none());
    }

    #[test]
    fn check_all_and_none() {
        let mut m = model(&["a", "b"]);
        m.set_all_checked(false);
        assert!(m.entries.iter().all(|e| !e.checked));
        m.set_all_checked(true);
        assert!(m.entries.iter().all(|e| e.checked));
    }

    #[test]
    fn batch_uses_checked_scans_and_enabled_rectangles() {
        let mut m = model(&["a.png", "b.png", "c.png"]);
        detected(&mut m, "a.png", 0, 3);
        m.entries[0].items[1].enabled = false;
        m.entries[2].checked = false;
        let jobs = m.batch_jobs();
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0].0, p("a.png"));
        assert_eq!(
            jobs[0].1.as_ref().unwrap().len(),
            2,
            "disabled rectangle skipped"
        );
        assert_eq!(jobs[1].0, p("b.png"));
        assert!(jobs[1].1.is_none(), "not analysed: worker detects");
    }

    // ---- rectangle editing

    #[test]
    fn add_rect_selects_it_and_marks_manual() {
        let mut m = model(&["a.png"]);
        m.add_rect((1000, 800));
        let e = &m.entries[0];
        assert!(e.manual && e.state == State::Done);
        assert_eq!(m.sel_rect, Some(0));
        let r = e.items[0].rect;
        assert_eq!(r.center, (500.0, 400.0));
        assert!((r.width - 300.0).abs() < 1e-2 && (r.height - 240.0).abs() < 1e-2);
    }

    #[test]
    fn delete_rotate_and_angle_act_on_the_selected_rectangle() {
        let mut m = model(&["a.png"]);
        m.add_rect((1000, 800));
        m.add_rect((1000, 800));
        m.sel_rect = Some(0);
        m.rotate_selected(true);
        m.rotate_selected(true);
        m.rotate_selected(false);
        assert_eq!(m.entries[0].items[0].rect.quarters, 1);
        m.set_selected_angle(-7.5);
        assert!((m.entries[0].items[0].rect.angle_deg() + 7.5).abs() < 1e-4);
        assert_eq!(m.entries[0].items[1].rect.quarters, 0);
        m.delete_selected_rect();
        assert_eq!(m.entries[0].items.len(), 1);
        assert_eq!(m.sel_rect, None);
        m.rotate_selected(true); // nothing selected: no-op
        assert_eq!(m.entries[0].items[0].rect.quarters, 0);
    }

    #[test]
    fn hit_test_prefers_corner_handles_then_topmost_body() {
        let items = vec![
            Item {
                rect: PhotoRect::new((100.0, 100.0), 100.0, 100.0, 0.0),
                enabled: true,
            },
            Item {
                rect: PhotoRect::new((130.0, 100.0), 100.0, 100.0, 0.0),
                enabled: true,
            },
        ];
        // overlap region: the later (topmost) rectangle wins
        assert_eq!(
            hit_test(&items, None, (120.0, 100.0), 5.0),
            Some(Hit::Move(1))
        );
        // only rectangle 0 here
        assert_eq!(
            hit_test(&items, None, (60.0, 100.0), 5.0),
            Some(Hit::Move(0))
        );
        assert_eq!(hit_test(&items, None, (500.0, 500.0), 5.0), None);
        // selected rectangle 0: its bottom-right corner (150,150) is a handle, even though
        // rectangle 1 covers that point
        assert_eq!(
            hit_test(&items, Some(0), (151.0, 149.0), 5.0),
            Some(Hit::Corner(0, 2))
        );
        // corners of non-selected rectangles are not handles
        assert_eq!(
            hit_test(&items, Some(1), (151.0, 149.0), 5.0),
            Some(Hit::Move(1))
        );
    }

    #[test]
    fn dragging_a_corner_keeps_the_opposite_corner_fixed() {
        for corner in 0..4 {
            let mut r = rect();
            let opposite = r.corners()[(corner + 2) % 4];
            let target = r.corners()[corner];
            let u = r.u;
            drag_corner(
                &mut r,
                corner,
                (target.0 + 17.0 * u.0, target.1 + 17.0 * u.1),
            );
            let now = r.corners()[(corner + 2) % 4];
            assert!(
                (now.0 - opposite.0).hypot(now.1 - opposite.1) < 1e-2,
                "corner {corner}"
            );
            // dragged 17px along the width axis: width changes by 17, height not at all
            assert!(
                ((r.width - 80.0).abs() - 17.0).abs() < 1e-2,
                "corner {corner}: width {}",
                r.width
            );
            assert!((r.height - 60.0).abs() < 1e-2);
            assert!((r.angle_deg() - 10.0).abs() < 1e-3, "tilt unchanged");
        }
    }

    #[test]
    fn dragging_past_the_opposite_corner_keeps_a_minimum_size() {
        let mut r = rect();
        let opposite = r.corners()[0];
        drag_corner(&mut r, 2, (opposite.0, opposite.1));
        assert!(r.width >= 8.0 && r.height >= 8.0);
    }

    #[test]
    fn moving_a_rectangle() {
        let mut m = model(&["a.png"]);
        m.add_rect((1000, 800));
        m.move_rect(0, 10.0, -5.0);
        assert_eq!(m.entries[0].items[0].rect.center, (510.0, 395.0));
        m.move_rect(7, 1.0, 1.0); // bad index: ignored
        m.drag_corner(7, 0, (0.0, 0.0));
    }
}
