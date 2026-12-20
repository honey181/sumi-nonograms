use crate::history::{CellDelta, PuzzleDoc, UndoAction};
use crate::layout::PuzzleLayout;
use crate::prefs::Preferences;
use crate::puzzle::CellState;
use crate::stroke::{point_to_segment_dist_sq, segments_intersect, Stroke, StrokePoint};
use std::collections::HashMap;

/// Live gesture tool mode while the stylus is touching the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTool {
    /// Normal smart paper pencil: free-draw graphite, scrub-to-fill, straight-line X, single X.
    SmartPencil,
    /// Forced raw graphite ink (suppresses all auto-conversion, e.g., holding Top button).
    RawPencil,
    /// Clean smudge-free eraser (thumb button or tail).
    Erase,
    /// Broad chisel marker: fills any touched cell solid black on contact (ideal for flat stylus tail!).
    FillBlack,
    /// Direct X-marking hold mode (if bound to a stylus button).
    MarkCross,
}

/// High-resolution 32×32 (1024-bin) interior cell coverage mask measuring true shaded area.
#[derive(Debug, Clone, Copy, Default)]
struct CellCoverage([u64; 16]);

impl CellCoverage {
    fn set_bin(&mut self, bx: i32, by: i32) {
        if (0..32).contains(&bx) && (0..32).contains(&by) {
            let idx = (by * 32 + bx) as usize;
            self.0[idx >> 6] |= 1u64 << (idx & 63);
        }
    }

    /// Stamps the true physical stroke thickness into the 32×32 grid around normalized `(u, v)`.
    /// Maps the usable inner 96% (`[0.02, 0.98]`, right up to the gridline walls) to the full grid
    /// so high thresholds (`75%`, `95%`, `100%`) genuinely require coloring almost the entire square.
    fn stamp_disc(&mut self, u: f32, v: f32, r_bins: f32) {
        let nu = ((u - 0.02) / 0.96).clamp(0.0, 0.9999);
        let nv = ((v - 0.02) / 0.96).clamp(0.0, 0.9999);
        let gx = nu * 32.0;
        let gy = nv * 32.0;
        let cx = gx as i32;
        let cy = gy as i32;
        // Always stamp the exact bin traversed so thin nibs never miss a cell bin.
        self.set_bin(cx, cy);
        if r_bins > 0.50 {
            let r_sq = r_bins * r_bins;
            let rad = r_bins.ceil() as i32;
            for dy in -rad..=rad {
                let ny = cy + dy;
                if !(0..32).contains(&ny) {
                    continue;
                }
                let by_c = ny as f32 + 0.5;
                for dx in -rad..=rad {
                    let nx = cx + dx;
                    if !(0..32).contains(&nx) {
                        continue;
                    }
                    let bx_c = nx as f32 + 0.5;
                    let d_sq = (bx_c - gx) * (bx_c - gx) + (by_c - gy) * (by_c - gy);
                    if d_sq <= r_sq {
                        self.set_bin(nx, ny);
                    }
                }
            }
        }
    }

    fn count_ones(self) -> u32 {
        self.0.iter().map(|w| w.count_ones()).sum()
    }

    fn fraction(self) -> f32 {
        self.count_ones() as f32 / 1024.0
    }
}

/// Converts a stroke's pixel width into 32×32 cell-grid bin radius matching true physical ink width.
fn stroke_radius_bins(nib_px: f32, cell_size: f32) -> f32 {
    let bin_px = ((cell_size * 0.96) / 32.0).max(1.0);
    ((nib_px * 0.50) / bin_px).clamp(0.35, 5.2)
}

/// Real-time shading telemetry accumulated for one grid cell during an active stroke.
#[derive(Debug, Clone)]
struct CellScrubStats {
    intra_len: f32,
    reversals: u32,
    accum_dx: f32,
    accum_dy: f32,
    last_dir: Option<(f32, f32)>,
    /// 32×32 micro-coverage bitmask (1024 bins) measuring true visual % of the cell shaded!
    cov: CellCoverage,
    /// Number of prior saved pencil strokes already intersecting this cell.
    prior_strokes: u32,
    passed_core: bool,
    snapped: bool,
}

impl CellScrubStats {
    fn new(
        u: f32,
        v: f32,
        r_bins: f32,
        seeded_cov: CellCoverage,
        prior_strokes: u32,
    ) -> Self {
        let mut s = Self {
            intra_len: 0.0,
            reversals: 0,
            accum_dx: 0.0,
            accum_dy: 0.0,
            last_dir: None,
            cov: seeded_cov,
            prior_strokes,
            passed_core: is_in_core(u, v) || seeded_cov.count_ones() >= 96,
            snapped: false,
        };
        s.cov.stamp_disc(u, v, r_bins);
        s
    }

    fn coverage(&self) -> f32 {
        self.cov.fraction()
    }

    #[allow(clippy::too_many_arguments)]
    fn update(
        &mut self,
        dx: f32,
        dy: f32,
        seg_len: f32,
        u: f32,
        v: f32,
        r_bins: f32,
        cell_size: f32,
    ) {
        self.intra_len += seg_len;
        self.cov.stamp_disc(u, v, r_bins);
        if is_in_core(u, v) {
            self.passed_core = true;
        }

        // Accumulate small sub-movements before updating direction vector to reject jitter.
        self.accum_dx += dx;
        self.accum_dy += dy;
        let accum_len = (self.accum_dx * self.accum_dx + self.accum_dy * self.accum_dy).sqrt();
        let min_step = (cell_size * 0.10).max(3.5);
        if accum_len >= min_step {
            let dir = (self.accum_dx / accum_len, self.accum_dy / accum_len);
            if let Some(prev) = self.last_dir {
                let dot = prev.0 * dir.0 + prev.1 * dir.1;
                if dot < -0.25 {
                    self.reversals += 1;
                }
            }
            self.last_dir = Some(dir);
            self.accum_dx = 0.0;
            self.accum_dy = 0.0;
        }
    }
}

fn is_in_core(u: f32, v: f32) -> bool {
    (0.18..=0.82).contains(&u) && (0.18..=0.82).contains(&v)
}

/// Seeds a cell's 16×16 coverage mask and prior stroke count from existing raw pencil strokes inside `(r, c)`,
/// so relaxing multi-stroke coloring naturally accumulates toward the fill threshold without breaking two-slash `×`.
/// Saved `doc.strokes` live in canonical grid units (`[c, c+1] × [r, r+1]`).
fn existing_cell_coverage(
    doc: &PuzzleDoc,
    layout: &PuzzleLayout,
    r: usize,
    c: usize,
) -> (CellCoverage, u32) {
    let mut cov = CellCoverage::default();
    let mut prior_strokes = 0u32;
    let cell_size = layout.cell_size as f32;
    let cx0 = c as f32;
    let cx1 = cx0 + 1.0;
    let cy0 = r as f32;
    let cy1 = cy0 + 1.0;
    let step = 1.0 / 48.0;
    for st in &doc.strokes {
        if st.bounds.max_x < cx0 || st.bounds.min_x > cx1 || st.bounds.max_y < cy0 || st.bounds.min_y > cy1 {
            continue;
        }
        let r_bins = stroke_radius_bins(st.base_width, cell_size);
        let mut touched_this_stroke = false;
        let mut prev: Option<StrokePoint> = None;
        for &p in &st.points {
            if let Some(a) = prev {
                let min_x = a.x.min(p.x);
                let max_x = a.x.max(p.x);
                let min_y = a.y.min(p.y);
                let max_y = a.y.max(p.y);
                if max_x >= cx0 && min_x <= cx1 && max_y >= cy0 && min_y <= cy1 {
                    let d = a.dist(p);
                    let steps = ((d / step).ceil() as usize).max(1);
                    for i in 0..=steps {
                        let t = i as f32 / steps as f32;
                        let gx = a.x + (p.x - a.x) * t;
                        let gy = a.y + (p.y - a.y) * t;
                        if layout.grid_to_cell(gx, gy) == Some((r, c)) {
                            cov.stamp_disc(gx - cx0, gy - cy0, r_bins);
                            touched_this_stroke = true;
                        }
                    }
                }
            } else if layout.grid_to_cell(p.x, p.y) == Some((r, c)) {
                cov.stamp_disc(p.x - cx0, p.y - cy0, r_bins);
                touched_this_stroke = true;
            }
            prev = Some(p);
        }
        if touched_this_stroke {
            prior_strokes += 1;
        }
    }
    (cov, prior_strokes)
}

/// Outcome returned when a stroke progresses or finishes, driving targeted dirty refreshes.
#[derive(Debug, Default)]
pub struct GestureUpdate {
    /// Cells newly snapped to Filled/Crossed/Empty during this step.
    pub changed_cells: Vec<(usize, usize)>,
    /// True if any Filled/TrialFilled state changed (so the 1:1 mini-preview corner needs updating).
    pub filled_changed: bool,
    /// True when `finish()` committed an undoable document change (even if cells were already blitted live).
    pub committed_changes: bool,
    /// Tight page-coordinate bounding box of everything touched (cells + strokes) for partial E-Ink blits.
    pub dirty_bounds: Option<crate::stroke::Bounds>,
    /// True if the whole puzzle canvas should re-composite (e.g., stroke removed/erased/converted).
    pub needs_full_recomposite: bool,
    /// Current live drag span count (used only if optional drag_length_counter is enabled).
    pub live_span_count: Option<usize>,
}

impl GestureUpdate {
    fn include_bounds(&mut self, b: crate::stroke::Bounds) {
        self.dirty_bounds = Some(match self.dirty_bounds {
            Some(prev) => crate::stroke::Bounds {
                min_x: prev.min_x.min(b.min_x),
                min_y: prev.min_y.min(b.min_y),
                max_x: prev.max_x.max(b.max_x),
                max_y: prev.max_y.max(b.max_y),
            },
            None => b,
        });
    }

    fn include_cell(&mut self, layout: &PuzzleLayout, r: usize, c: usize) {
        let cr = layout.cell_rect(r, c);
        self.include_bounds(crate::stroke::Bounds {
            min_x: cr.x0 as f32,
            min_y: cr.y0 as f32,
            max_x: cr.x1 as f32,
            max_y: cr.y1 as f32,
        });
    }
}

/// Active stylus session while the pen is touching the screen.
pub struct ActiveGesture {
    pub tool: ActiveTool,
    /// Raw graphite stroke being built (if drawing).
    pub stroke: Option<Stroke>,
    /// Per-cell shading metrics while `SmartPencil` is active.
    cell_stats: HashMap<(usize, usize), CellScrubStats>,
    /// True once at least one cell was auto-filled during this pen-down.
    pub coloring_mode: bool,
    /// Original cell states before live auto-fills happened during this pen-down.
    live_fill_deltas: Vec<CellDelta>,
    /// Set of cell indices touched during an active Erase, FillBlack, or MarkCross drag.
    erased_cells: HashMap<usize, CellState>,
    erased_strokes: Vec<Stroke>,
    direct_fill_cells: HashMap<usize, CellState>,
    cross_drag_cells: HashMap<usize, CellState>,
    /// Previous point used to interpolate fast chisel-marker sweeps without skipping cells.
    last_direct_pt: Option<StrokePoint>,
}

impl ActiveGesture {
    pub fn begin(
        tool: ActiveTool,
        pt: StrokePoint,
        doc: &mut PuzzleDoc,
        layout: &PuzzleLayout,
        prefs: &Preferences,
    ) -> (Self, GestureUpdate) {
        let mut update = GestureUpdate::default();
        match tool {
            ActiveTool::SmartPencil | ActiveTool::RawPencil => {
                let id = doc.alloc_stroke_id();
                let nib_px = prefs.nib_base_px();
                let gpt = layout.page_point_to_grid(pt);
                let stroke = Stroke::new(id, gpt, nib_px, doc.trial_active);
                let mut cell_stats = HashMap::new();
                if let Some((r, c)) = layout.page_to_cell(pt.x, pt.y) {
                    let (u, v) = layout.cell_local_uv(r, c, pt.x, pt.y);
                    let (seed, prior) = existing_cell_coverage(doc, layout, r, c);
                    let r_bins = stroke_radius_bins(nib_px, layout.cell_size as f32);
                    cell_stats.insert((r, c), CellScrubStats::new(u, v, r_bins, seed, prior));
                }
                (
                    Self {
                        tool,
                        stroke: Some(stroke),
                        cell_stats,
                        coloring_mode: false,
                        live_fill_deltas: Vec::new(),
                        erased_cells: HashMap::new(),
                        erased_strokes: Vec::new(),
                        direct_fill_cells: HashMap::new(),
                        cross_drag_cells: HashMap::new(),
                        last_direct_pt: None,
                    },
                    update,
                )
            }
            ActiveTool::Erase => {
                let mut g = Self::empty_direct(tool, pt);
                g.apply_eraser_at(pt, doc, layout, &mut update);
                (g, update)
            }
            ActiveTool::FillBlack => {
                let mut g = Self::empty_direct(tool, pt);
                g.apply_direct_fill_at(pt, doc, layout, &mut update);
                (g, update)
            }
            ActiveTool::MarkCross => {
                let mut g = Self::empty_direct(tool, pt);
                g.apply_direct_cross_at(pt, doc, layout, &mut update);
                (g, update)
            }
        }
    }

    fn empty_direct(tool: ActiveTool, pt: StrokePoint) -> Self {
        Self {
            tool,
            stroke: None,
            cell_stats: HashMap::new(),
            coloring_mode: false,
            live_fill_deltas: Vec::new(),
            erased_cells: HashMap::new(),
            erased_strokes: Vec::new(),
            direct_fill_cells: HashMap::new(),
            cross_drag_cells: HashMap::new(),
            last_direct_pt: Some(pt),
        }
    }

    pub fn extend(
        &mut self,
        pt: StrokePoint,
        doc: &mut PuzzleDoc,
        layout: &PuzzleLayout,
        prefs: &Preferences,
    ) -> GestureUpdate {
        let mut update = GestureUpdate::default();
        match self.tool {
            ActiveTool::Erase => {
                self.interpolate_direct(pt, layout, |this, sample| {
                    this.apply_eraser_at(sample, doc, layout, &mut update);
                });
                update
            }
            ActiveTool::FillBlack => {
                self.interpolate_direct(pt, layout, |this, sample| {
                    this.apply_direct_fill_at(sample, doc, layout, &mut update);
                });
                if prefs.drag_length_counter && !self.direct_fill_cells.is_empty() {
                    update.live_span_count = Some(self.direct_fill_cells.len());
                }
                update
            }
            ActiveTool::MarkCross => {
                self.interpolate_direct(pt, layout, |this, sample| {
                    this.apply_direct_cross_at(sample, doc, layout, &mut update);
                });
                if prefs.drag_length_counter && !self.cross_drag_cells.is_empty() {
                    update.live_span_count = Some(self.cross_drag_cells.len());
                }
                update
            }
            ActiveTool::RawPencil => {
                if let Some(stroke) = &mut self.stroke {
                    let gpt = layout.page_point_to_grid(pt);
                    let min_d = 0.45 / layout.cell_size.max(1) as f32;
                    stroke.push_with_min_dist(gpt, min_d);
                }
                update
            }
            ActiveTool::SmartPencil => {
                let cell_size = layout.cell_size as f32;
                let gpt = layout.page_point_to_grid(pt);
                let min_d = 0.45 / cell_size.max(1.0);
                let prev_grid = {
                    let Some(stroke) = &mut self.stroke else {
                        return update;
                    };
                    let prev_g = *stroke.points.last().unwrap();
                    if !stroke.push_with_min_dist(gpt, min_d) {
                        return update;
                    }
                    prev_g
                };

                // Convert previous grid point to current page pixels for exact physical step math.
                let prev = layout.grid_point_to_page(prev_grid);
                let nib_px = self
                    .stroke
                    .as_ref()
                    .map(|s| s.base_width)
                    .unwrap_or_else(|| prefs.nib_base_px());
                let r_bins = stroke_radius_bins(nib_px, cell_size);
                let dist = prev.dist(pt);
                let step = (cell_size / 48.0).max(1.0);
                let steps = ((dist / step).ceil() as usize).max(1);
                let mut last_sample = prev;

                for i in 1..=steps {
                    let t = i as f32 / steps as f32;
                    let sx = prev.x + (pt.x - prev.x) * t;
                    let sy = prev.y + (pt.y - prev.y) * t;
                    let dx = sx - last_sample.x;
                    let dy = sy - last_sample.y;
                    let seg_len = (dx * dx + dy * dy).sqrt();
                    last_sample = StrokePoint::new(sx, sy, pt.pressure);

                    if let Some((r, c)) = layout.page_to_cell(sx, sy) {
                        let (u, v) = layout.cell_local_uv(r, c, sx, sy);
                        let trigger = {
                            let entry = self
                                .cell_stats
                                .entry((r, c))
                                .or_insert_with(|| {
                                    let (seed, prior) = existing_cell_coverage(doc, layout, r, c);
                                    CellScrubStats::new(u, v, r_bins, seed, prior)
                                });
                            entry.update(dx, dy, seg_len, u, v, r_bins, cell_size);
                            if prefs.auto_fill_shaded
                                && !entry.snapped
                                && should_trigger_shaded_fill(entry, cell_size, prefs)
                            {
                                entry.snapped = true;
                                true
                            } else {
                                false
                            }
                        };
                        if trigger {
                            self.coloring_mode = true;
                            if prefs.live_trailing_fill {
                                self.snap_cell_filled(r, c, doc, layout, &mut update);
                            }
                        }
                    }
                }

                // Independent Line Out-and-Back Fill (strictly active ONLY when auto_fill_line_back is ON).
                if prefs.auto_fill_line_back {
                    let line_back_cells = self.stroke.as_ref().and_then(|s| {
                        detect_back_and_forth_fill_strip(s, layout)
                            .or_else(|| detect_single_cell_line_back(s, layout).map(|rc| vec![rc]))
                    });
                    if let Some(strip_cells) = line_back_cells {
                        self.coloring_mode = true;
                        for (r, c) in strip_cells {
                            let entry = self
                                .cell_stats
                                .entry((r, c))
                                .or_insert_with(|| {
                                    let (seed, prior) = existing_cell_coverage(doc, layout, r, c);
                                    CellScrubStats::new(0.5, 0.5, r_bins, seed, prior)
                                });
                            entry.snapped = true;
                            if prefs.live_trailing_fill {
                                self.snap_cell_filled(r, c, doc, layout, &mut update);
                            }
                        }
                    }
                }

                // Compute live drag length feedback (only shown when user opts into drag_length_counter).
                if prefs.drag_length_counter {
                    if self.coloring_mode {
                        let n = self.cell_stats.values().filter(|s| s.snapped).count();
                        if n > 0 {
                            update.live_span_count = Some(n);
                        }
                    } else if let Some(stroke) = self.stroke.as_ref() {
                        if let Some(line_cells) =
                            detect_straight_cross_line(stroke, layout, doc, prefs)
                        {
                            update.live_span_count = Some(line_cells.len());
                        }
                    }
                }

                update
            }
        }
    }

    pub fn finish(
        mut self,
        doc: &mut PuzzleDoc,
        layout: &PuzzleLayout,
        prefs: &Preferences,
    ) -> GestureUpdate {
        let mut update = GestureUpdate::default();
        match self.tool {
            ActiveTool::Erase => {
                let cells: Vec<CellDelta> = self
                    .erased_cells
                    .into_iter()
                    .map(|(index, before)| CellDelta {
                        index,
                        before,
                        after: CellState::Empty,
                    })
                    .collect();
                if !cells.is_empty() || !self.erased_strokes.is_empty() {
                    doc.record_action(UndoAction::EraseBatch {
                        removed_strokes: self.erased_strokes,
                        cells,
                    });
                    update.committed_changes = true;
                }
                update
            }
            ActiveTool::FillBlack => {
                let target = if doc.trial_active {
                    CellState::TrialFilled
                } else {
                    CellState::Filled
                };
                let cells: Vec<CellDelta> = self
                    .direct_fill_cells
                    .into_iter()
                    .map(|(index, before)| CellDelta {
                        index,
                        before,
                        after: target,
                    })
                    .collect();
                if !cells.is_empty() {
                    doc.record_action(UndoAction::ConvertStrokesToCells {
                        removed_strokes: Vec::new(),
                        cells,
                    });
                    update.committed_changes = true;
                }
                update
            }
            ActiveTool::MarkCross => {
                let target = if doc.trial_active {
                    CellState::TrialCrossed
                } else {
                    CellState::Crossed
                };
                let cells: Vec<CellDelta> = self
                    .cross_drag_cells
                    .into_iter()
                    .map(|(index, before)| CellDelta {
                        index,
                        before,
                        after: target,
                    })
                    .collect();
                if !cells.is_empty() {
                    doc.record_action(UndoAction::ConvertStrokesToCells {
                        removed_strokes: Vec::new(),
                        cells,
                    });
                    update.committed_changes = true;
                }
                update
            }
            ActiveTool::RawPencil => {
                if let Some(stroke) = self.stroke {
                    update.include_bounds(
                        layout
                            .grid_bounds_to_page(stroke.bounds)
                            .expand(stroke.base_width + 6.0),
                    );
                    doc.push_raw_stroke(stroke);
                    update.committed_changes = true;
                }
                update
            }
            ActiveTool::SmartPencil => {
                let Some(stroke) = self.stroke.take() else {
                    return update;
                };
                update.include_bounds(
                    layout
                        .grid_bounds_to_page(stroke.bounds)
                        .expand(stroke.base_width + 6.0),
                );

                // Case 1: Auto-fill (Line Out-and-Back Fill and/or Color-In % Shaded).
                if prefs.auto_fill_line_back {
                    let line_back_cells = detect_back_and_forth_fill_strip(&stroke, layout)
                        .or_else(|| detect_single_cell_line_back(&stroke, layout).map(|rc| vec![rc]));
                    if let Some(strip_cells) = line_back_cells {
                        self.coloring_mode = true;
                        let r_bins = stroke_radius_bins(stroke.base_width, layout.cell_size as f32);
                        for (r, c) in strip_cells {
                            let entry = self
                                .cell_stats
                                .entry((r, c))
                                .or_insert_with(|| {
                                    let (seed, prior) = existing_cell_coverage(doc, layout, r, c);
                                    CellScrubStats::new(0.5, 0.5, r_bins, seed, prior)
                                });
                            entry.snapped = true;
                        }
                    }
                }

                if self.coloring_mode && prefs.any_auto_fill_enabled() {
                    // Commit all triggered cells (idempotent for any cells already snapped live).
                    let triggered: Vec<(usize, usize)> = self
                        .cell_stats
                        .iter()
                        .filter(|(_, s)| s.snapped)
                        .map(|(&rc, _)| rc)
                        .collect();
                    for (r, c) in triggered {
                        self.snap_cell_filled(r, c, doc, layout, &mut update);
                    }

                    if !self.live_fill_deltas.is_empty() {
                        // Also fold any prior raw shading strokes confined inside these newly snapped
                        // cells into the atomic Undo-Snap batch so zero stray pencil whiskers linger!
                        let pad = 0.18f32;
                        let snapped_cells: Vec<(usize, usize)> = self
                            .live_fill_deltas
                            .iter()
                            .map(|d| {
                                let r = d.index / doc.width;
                                let c = d.index % doc.width;
                                update.include_cell(layout, r, c);
                                (r, c)
                            })
                            .collect();
                        let prior_ids: Vec<u64> = doc
                            .strokes
                            .iter()
                            .filter(|st| st.is_trial == stroke.is_trial && !st.points.is_empty())
                            .filter(|st| {
                                let inside = st
                                    .points
                                    .iter()
                                    .filter(|p| {
                                        snapped_cells.iter().any(|&(r, c)| {
                                            p.x >= c as f32 - pad
                                                && p.x <= (c + 1) as f32 + pad
                                                && p.y >= r as f32 - pad
                                                && p.y <= (r + 1) as f32 + pad
                                        })
                                    })
                                    .count();
                                inside * 4 >= st.points.len() * 3
                            })
                            .map(|st| {
                                update.include_bounds(
                                    layout
                                        .grid_bounds_to_page(st.bounds)
                                        .expand(st.base_width + 6.0),
                                );
                                st.id
                            })
                            .collect();
                        update.filled_changed = true;
                        update.committed_changes = true;
                        doc.record_snap_conversion(stroke, &prior_ids, self.live_fill_deltas);
                        update.needs_full_recomposite = true;
                        return update;
                    }
                    // If every scrubbed cell was already filled, drop the redundant scribble cleanly.
                    update.needs_full_recomposite = true;
                    return update;
                }

                // Case 2: Multi-cell straight monotonic line through cell centers -> Row/Column of X's!
                if prefs.auto_x_line_enabled {
                    if let Some(line_cells) = detect_straight_cross_line(&stroke, layout, doc, prefs)
                    {
                        let target = if doc.trial_active {
                            CellState::TrialCrossed
                        } else {
                            CellState::Crossed
                        };
                        let mut deltas = Vec::new();
                        for (r, c) in line_cells {
                            let idx = doc.cell_idx(r, c);
                            let before = doc.cells[idx];
                            // Never overwrite an existing solid filled square with an accidental X pass!
                            if before == CellState::Empty {
                                deltas.push(CellDelta {
                                    index: idx,
                                    before,
                                    after: target,
                                });
                                update.changed_cells.push((r, c));
                                update.include_cell(layout, r, c);
                            }
                        }
                        if !deltas.is_empty() {
                            doc.record_snap_conversion(stroke, &[], deltas);
                            update.committed_changes = true;
                            update.needs_full_recomposite = true;
                            return update;
                        }
                    }
                }

                // Case 3: Single-cell X (two intersecting diagonal strokes inside one cell)!
                if prefs.auto_x_single_enabled {
                    if let Some((r, c, partner_id)) =
                        detect_single_cell_cross(&stroke, layout, doc)
                    {
                        let idx = doc.cell_idx(r, c);
                        let before = doc.cells[idx];
                        if before == CellState::Empty {
                            if let Some(partner) = doc.strokes.iter().find(|s| s.id == partner_id) {
                                update.include_bounds(
                                    layout
                                        .grid_bounds_to_page(partner.bounds)
                                        .expand(partner.base_width + 6.0),
                                );
                            }
                            update.include_cell(layout, r, c);
                            let target = if doc.trial_active {
                                CellState::TrialCrossed
                            } else {
                                CellState::Crossed
                            };
                            doc.record_snap_conversion(
                                stroke,
                                &[partner_id],
                                vec![CellDelta {
                                    index: idx,
                                    before,
                                    after: target,
                                }],
                            );
                            update.changed_cells.push((r, c));
                            update.committed_changes = true;
                            update.needs_full_recomposite = true;
                            return update;
                        }
                    }
                }

                // Case 4: Pure freehand graphite pencil note!
                doc.push_raw_stroke(stroke);
                update.committed_changes = true;
                update
            }
        }
    }

    fn snap_cell_filled(
        &mut self,
        row: usize,
        col: usize,
        doc: &mut PuzzleDoc,
        layout: &PuzzleLayout,
        update: &mut GestureUpdate,
    ) {
        let idx = doc.cell_idx(row, col);
        let before = doc.cells[idx];
        let target = if doc.trial_active {
            CellState::TrialFilled
        } else {
            CellState::Filled
        };
        if before != target && !before.is_filled() {
            doc.cells[idx] = target;
            self.live_fill_deltas.push(CellDelta {
                index: idx,
                before,
                after: target,
            });
            update.changed_cells.push((row, col));
            update.filled_changed = true;
            update.include_cell(layout, row, col);
            update.needs_full_recomposite = true;
        }
    }

    fn apply_eraser_at(
        &mut self,
        pt: StrokePoint,
        doc: &mut PuzzleDoc,
        layout: &PuzzleLayout,
        update: &mut GestureUpdate,
    ) {
        // Erase grid cell state under eraser tip.
        if let Some((r, c)) = layout.page_to_cell(pt.x, pt.y) {
            let idx = doc.cell_idx(r, c);
            let cur = doc.cells[idx];
            if cur != CellState::Empty {
                if cur.is_filled() {
                    update.filled_changed = true;
                }
                self.erased_cells.entry(idx).or_insert(cur);
                doc.cells[idx] = CellState::Empty;
                update.changed_cells.push((r, c));
                update.include_cell(layout, r, c);
                update.needs_full_recomposite = true;
            }
        }

        // Erase any freehand graphite strokes touching the eraser tip (strokes live in grid units).
        let cell_size = layout.cell_size.max(1) as f32;
        let radius_px = (cell_size * 0.28).clamp(11.0, 22.0);
        let radius_grid = radius_px / cell_size;
        let (gx, gy) = layout.page_to_grid(pt.x, pt.y);
        let mut keep = Vec::with_capacity(doc.strokes.len());
        let mut hit_any = false;
        for s in doc.strokes.drain(..) {
            if s.hits_circle_grid(gx, gy, radius_grid, cell_size) {
                update.include_bounds(
                    layout
                        .grid_bounds_to_page(s.bounds)
                        .expand(s.base_width + 6.0),
                );
                self.erased_strokes.push(s);
                hit_any = true;
            } else {
                keep.push(s);
            }
        }
        doc.strokes = keep;
        if hit_any {
            update.needs_full_recomposite = true;
        }
    }

    fn interpolate_direct<F: FnMut(&mut Self, StrokePoint)>(
        &mut self,
        pt: StrokePoint,
        layout: &PuzzleLayout,
        mut f: F,
    ) {
        if let Some(prev) = self.last_direct_pt {
            let dist = prev.dist(pt);
            let step = (layout.cell_size as f32 * 0.25).max(5.0);
            let steps = ((dist / step).ceil() as usize).max(1);
            for i in 1..=steps {
                let t = i as f32 / steps as f32;
                let s = StrokePoint::new(
                    prev.x + (pt.x - prev.x) * t,
                    prev.y + (pt.y - prev.y) * t,
                    pt.pressure,
                );
                f(self, s);
            }
        } else {
            f(self, pt);
        }
        self.last_direct_pt = Some(pt);
    }

    fn apply_direct_fill_at(
        &mut self,
        pt: StrokePoint,
        doc: &mut PuzzleDoc,
        layout: &PuzzleLayout,
        update: &mut GestureUpdate,
    ) {
        if let Some((r, c)) = layout.page_to_cell(pt.x, pt.y) {
            // Subtle 8% inner-margin grace so brisk sweeps along a row don't accidentally
            // clip an adjacent row by grazing 1-2 px over a gridline.
            let (u, v) = layout.cell_local_uv(r, c, pt.x, pt.y);
            if !(0.08..=0.92).contains(&u) || !(0.08..=0.92).contains(&v) {
                return;
            }
            let idx = doc.cell_idx(r, c);
            let cur = doc.cells[idx];
            let target = if doc.trial_active {
                CellState::TrialFilled
            } else {
                CellState::Filled
            };
            if cur != target && !cur.is_filled() {
                self.direct_fill_cells.entry(idx).or_insert(cur);
                doc.cells[idx] = target;
                update.changed_cells.push((r, c));
                update.filled_changed = true;
                update.include_cell(layout, r, c);
                update.needs_full_recomposite = true;
            }
        }
    }

    fn apply_direct_cross_at(
        &mut self,
        pt: StrokePoint,
        doc: &mut PuzzleDoc,
        layout: &PuzzleLayout,
        update: &mut GestureUpdate,
    ) {
        if let Some((r, c)) = layout.page_to_cell(pt.x, pt.y) {
            let (u, v) = layout.cell_local_uv(r, c, pt.x, pt.y);
            if !(0.08..=0.92).contains(&u) || !(0.08..=0.92).contains(&v) {
                return;
            }
            let idx = doc.cell_idx(r, c);
            let cur = doc.cells[idx];
            let target = if doc.trial_active {
                CellState::TrialCrossed
            } else {
                CellState::Crossed
            };
            if cur == CellState::Empty {
                self.cross_drag_cells.entry(idx).or_insert(cur);
                doc.cells[idx] = target;
                update.changed_cells.push((r, c));
                update.include_cell(layout, r, c);
                update.needs_full_recomposite = true;
            }
        }
    }

    /// Returns whether a point lies inside a cell already live-snapped during this stroke,
    /// allowing the live renderer to hide messy ink inside already-filled cells.
    pub fn is_cell_live_snapped(&self, cell: Option<(usize, usize)>) -> bool {
        cell.and_then(|rc| self.cell_stats.get(&rc))
            .map(|s| s.snapped)
            .unwrap_or(false)
    }
}

/// Evaluates whether a cell qualifies for solid black fill strictly via interior area shading (`% Shaded`).
fn should_trigger_shaded_fill(
    stats: &CellScrubStats,
    cell_size: f32,
    prefs: &Preferences,
) -> bool {
    let ratio = stats.intra_len / cell_size;
    let cov = stats.coverage();
    let target_cov = if prefs.fill_percent >= 100 {
        0.99
    } else {
        prefs.fill_percent_fraction()
    };
    // Never let 1 or 2 straight non-reversing slashes (like drawing an `×`!) trigger auto-fill.
    let has_shading_motion =
        stats.reversals >= 1 || stats.prior_strokes >= 2 || ratio >= 1.55;
    stats.passed_core && has_shading_motion && cov >= target_cov
}

/// Detects a narrow straight line going out and back inside a single square (horizontal, vertical, or diagonal).
/// Rejects broad 2D coloring/zigzags so `Line Out-and-Back Fill` stays strictly distinct from `Color-In Fill (% Shaded)`.
fn detect_single_cell_line_back(stroke: &Stroke, layout: &PuzzleLayout) -> Option<(usize, usize)> {
    if stroke.points.len() < 3 {
        return None;
    }
    let first = stroke.points[0];
    let mut peak_idx = 0usize;
    let mut leg_len = 0.0f32;
    for (i, &p) in stroke.points.iter().enumerate().skip(1) {
        let d = first.dist(p);
        if d > leg_len {
            leg_len = d;
            peak_idx = i;
        }
    }
    if !(0.32..=1.35).contains(&leg_len) || peak_idx + 1 >= stroke.points.len() {
        return None;
    }
    let peak = stroke.points[peak_idx];
    let ax = (peak.x - first.x) / leg_len;
    let ay = (peak.y - first.y) / leg_len;

    let mut max_perp = 0.0f32;
    let mut sum_perp = 0.0f32;
    for &p in &stroke.points {
        let perp = ((p.x - first.x) * (-ay) + (p.y - first.y) * ax).abs();
        max_perp = max_perp.max(perp);
        sum_perp += perp;
    }
    if max_perp > 0.30 || sum_perp / stroke.points.len() as f32 > 0.16 {
        return None;
    }

    let mut min_after_proj = f32::INFINITY;
    for &p in &stroke.points[peak_idx + 1..] {
        let proj = (p.x - first.x) * ax + (p.y - first.y) * ay;
        min_after_proj = min_after_proj.min(proj);
    }
    let return_dist = leg_len - min_after_proj;
    if return_dist < 0.28 || return_dist < leg_len * 0.42 || min_after_proj < -0.35 {
        return None;
    }

    let mid_x = 0.5 * (first.x + peak.x);
    let mid_y = 0.5 * (first.y + peak.y);
    let (row, col) = layout.grid_to_cell(mid_x, mid_y)?;

    let mut hit_core = false;
    let mut inside = 0usize;
    let x0 = col as f32 - 0.22;
    let x1 = (col + 1) as f32 + 0.22;
    let y0 = row as f32 - 0.22;
    let y1 = (row + 1) as f32 + 0.22;
    let in_core = |gx: f32, gy: f32| {
        let u = gx - col as f32;
        let v = gy - row as f32;
        (0.16..=0.84).contains(&u) && (0.16..=0.84).contains(&v)
    };
    if in_core(mid_x, mid_y) {
        hit_core = true;
    }
    for &p in &stroke.points {
        if p.x >= x0 && p.x <= x1 && p.y >= y0 && p.y <= y1 {
            inside += 1;
        }
        if in_core(p.x, p.y) {
            hit_core = true;
        }
    }
    if !hit_core || inside * 10 < stroke.points.len() * 7 {
        return None;
    }

    Some((row, col))
}

/// Trims tiny pen-down or pen-lift direction-reversal hooks (up to 2 samples and `max_hook`
/// grid-unit length from each end) so quick brisk strokes don't fail straightness/monotonicity checks.
fn trim_endpoint_hooks(points: &[StrokePoint], max_hook: f32) -> &[StrokePoint] {
    if points.len() < 4 {
        return points;
    }
    let mut start = 0usize;
    let mut end = points.len();

    // Trim trailing lift hooks.
    let mut trimmed_end = 0.0f32;
    let mut end_steps = 0usize;
    while end - start >= 4 && end_steps < 2 {
        let a = points[start];
        let prev = points[end - 2];
        let last = points[end - 1];
        let seg_dx = last.x - prev.x;
        let seg_dy = last.y - prev.y;
        let seg_len = (seg_dx * seg_dx + seg_dy * seg_dy).sqrt();
        let chord_dx = prev.x - a.x;
        let chord_dy = prev.y - a.y;
        let dot = seg_dx * chord_dx + seg_dy * chord_dy;
        if dot < 0.0 && trimmed_end + seg_len <= max_hook {
            trimmed_end += seg_len;
            end -= 1;
            end_steps += 1;
        } else {
            break;
        }
    }

    // Trim leading pen-down hooks.
    let mut trimmed_start = 0.0f32;
    let mut start_steps = 0usize;
    while end - start >= 4 && start_steps < 2 {
        let first = points[start];
        let next = points[start + 1];
        let b = points[end - 1];
        let seg_dx = next.x - first.x;
        let seg_dy = next.y - first.y;
        let seg_len = (seg_dx * seg_dx + seg_dy * seg_dy).sqrt();
        let chord_dx = b.x - next.x;
        let chord_dy = b.y - next.y;
        let dot = seg_dx * chord_dx + seg_dy * chord_dy;
        if dot < 0.0 && trimmed_start + seg_len <= max_hook {
            trimmed_start += seg_len;
            start += 1;
            start_steps += 1;
        } else {
            break;
        }
    }

    &points[start..end]
}

fn polyline_length(points: &[StrokePoint]) -> f32 {
    points.windows(2).map(|w| w[0].dist(w[1])).sum()
}

/// Detects a deliberate back-and-forth strip stroke along a single row or column (>= 2 cells),
/// including clean dead-straight out-and-back lines with zero vertical wobble.
/// Operates directly in canonical grid units (`[0..cols] × [0..rows]`, cell size = 1.0).
fn detect_back_and_forth_fill_strip(
    stroke: &Stroke,
    layout: &PuzzleLayout,
) -> Option<Vec<(usize, usize)>> {
    if stroke.points.len() < 3 {
        return None;
    }

    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for p in &stroke.points {
        min_x = min_x.min(p.x);
        max_x = max_x.max(p.x);
        min_y = min_y.min(p.y);
        max_y = max_y.max(p.y);
    }
    let span_x = max_x - min_x;
    let span_y = max_y - min_y;

    let is_horizontal = if span_x >= span_y {
        if span_x < 0.85 || span_y > 1.25 || (span_x < span_y * 1.45 && span_y > 0.85) {
            return None;
        }
        true
    } else {
        if span_y < 0.85 || span_x > 1.25 || (span_y < span_x * 1.45 && span_x > 0.85) {
            return None;
        }
        false
    };

    let (min_a, max_a, span_a, grid_limit, perp_cells, perp_limit) = if is_horizontal {
        (min_x, max_x, span_x, layout.cols as f32, layout.rows, layout.rows as f32)
    } else {
        (min_y, max_y, span_y, layout.rows as f32, layout.cols, layout.cols as f32)
    };

    let clamped_min = min_a.max(0.0);
    let clamped_max = max_a.min(grid_limit);
    let in_grid = (clamped_max - clamped_min).max(0.0);
    if in_grid < span_a * 0.50 || in_grid < 0.85 {
        return None;
    }

    // Center-corridor check along the perpendicular axis (keeps gridline & margin notes raw!).
    let mut in_perps: Vec<f32> = stroke
        .points
        .iter()
        .filter(|p| {
            let a = if is_horizontal { p.x } else { p.y };
            a >= 0.0 && a <= grid_limit
        })
        .map(|p| if is_horizontal { p.y } else { p.x })
        .collect();
    if in_perps.is_empty() {
        return None;
    }
    in_perps.sort_by(|a, b| a.total_cmp(b));
    let med_p = in_perps[in_perps.len() / 2];
    if med_p < -0.20 || med_p >= perp_limit + 0.20 {
        return None;
    }
    let line_idx = (med_p.floor() as isize).clamp(0, perp_cells as isize - 1) as usize;
    let center = line_idx as f32 + 0.5;

    let mut sum_dev = 0.0f32;
    let mut in_corridor = 0usize;
    for &pv in &in_perps {
        let dev = (pv - center).abs();
        if dev > 0.90 {
            return None;
        }
        if dev <= 0.44 {
            in_corridor += 1;
        }
        sum_dev += dev;
    }
    let mean_dev = sum_dev / in_perps.len() as f32;
    if mean_dev > 0.36 || in_corridor * 100 < in_perps.len() * 60 {
        return None;
    }

    // Extremum-tracking reversal check along the primary axis.
    let deadzone = 0.10f32;
    let first_a = if is_horizontal {
        stroke.points[0].x
    } else {
        stroke.points[0].y
    };
    let mut leg_start = first_a;
    let mut ext = first_a;
    let mut dir: i8 = 0;
    let mut pos_travel = 0.0f32;
    let mut neg_travel = 0.0f32;
    let mut turns = 0u32;

    for p in &stroke.points[1..] {
        let a = if is_horizontal { p.x } else { p.y };
        match dir {
            0 => {
                if a - leg_start >= deadzone {
                    dir = 1;
                    ext = a;
                } else if leg_start - a >= deadzone {
                    dir = -1;
                    ext = a;
                }
            }
            1 => {
                if a > ext {
                    ext = a;
                } else if ext - a >= deadzone {
                    pos_travel += ext - leg_start;
                    turns += 1;
                    leg_start = ext;
                    ext = a;
                    dir = -1;
                }
            }
            -1 => {
                if a < ext {
                    ext = a;
                } else if a - ext >= deadzone {
                    neg_travel += leg_start - ext;
                    turns += 1;
                    leg_start = ext;
                    ext = a;
                    dir = 1;
                }
            }
            _ => unreachable!(),
        }
    }
    match dir {
        1 => pos_travel += (ext - leg_start).max(0.0),
        -1 => neg_travel += (leg_start - ext).max(0.0),
        _ => {}
    }

    let min_dir_travel = pos_travel.min(neg_travel);
    if turns < 1 || min_dir_travel < 0.42 || min_dir_travel < (span_a * 0.22).min(0.80) {
        return None;
    }

    let primary_cells = if is_horizontal {
        layout.cols
    } else {
        layout.rows
    };
    let mut cells = Vec::new();
    for idx in 0..primary_cells {
        let e0 = idx as f32;
        let e1 = e0 + 1.0;
        let overlap = (clamped_max.min(e1) - clamped_min.max(e0)).max(0.0);
        if overlap >= 0.22 {
            if is_horizontal {
                cells.push((line_idx, idx));
            } else {
                cells.push((idx, line_idx));
            }
        }
    }
    if cells.len() >= 2 {
        Some(cells)
    } else {
        None
    }
}

/// Detects a clean, straight, monotonic line passing primarily through the center corridor
/// of >= 2 cells along one row or column -> converts to uniform X marks on pen-up.
/// Operates directly on canonical grid-unit strokes (`[0..cols] × [0..rows]`, cell size = 1.0),
/// so detection is 100% invariant across Portrait, Landscape, and Zoom levels.
fn detect_straight_cross_line(
    stroke: &Stroke,
    layout: &PuzzleLayout,
    _doc: &PuzzleDoc,
    _prefs: &Preferences,
) -> Option<Vec<(usize, usize)>> {
    let pts = trim_endpoint_hooks(&stroke.points, 0.22);
    if pts.len() < 2 {
        return None;
    }
    let first = *pts.first()?;
    let last = *pts.last()?;
    let dx = last.x - first.x;
    let dy = last.y - first.y;
    let end_dist = (dx * dx + dy * dy).sqrt();

    if end_dist < 0.80 {
        return None;
    }

    let total_len = polyline_length(pts);
    // Straightness check: curved scribbles, loops, or zig-zags fail immediately.
    if total_len / end_dist > 1.38 {
        return None;
    }

    // Must be clearly horizontal or clearly vertical (allows mild natural hand tilt).
    let is_horizontal = dx.abs() >= dy.abs() * 1.95;
    let is_vertical = dy.abs() >= dx.abs() * 1.95;
    if !is_horizontal && !is_vertical {
        return None;
    }

    // Monotonicity check along the travel axis (0.35 cell grace for natural lift wobble).
    let sign = if is_horizontal {
        dx.signum()
    } else {
        dy.signum()
    };
    let mut furthest = if is_horizontal {
        first.x * sign
    } else {
        first.y * sign
    };
    for p in pts {
        let proj = if is_horizontal {
            p.x * sign
        } else {
            p.y * sign
        };
        if proj < furthest - 0.35 {
            return None;
        }
        furthest = furthest.max(proj);
    }

    let gx0 = 0.0f32;
    let gx1 = layout.cols as f32;
    let gy0 = 0.0f32;
    let gy1 = layout.rows as f32;

    if is_horizontal {
        let min_x = first.x.min(last.x);
        let max_x = first.x.max(last.x);
        let travel_span = (max_x - min_x).max(0.05);
        let in_grid_x = (max_x.min(gx1) - min_x.max(gx0)).max(0.0);
        // Must spend at least half its travel inside the grid so margin notes never convert!
        if in_grid_x < travel_span * 0.50 || in_grid_x < 0.80 {
            return None;
        }

        let mut in_ys: Vec<f32> = pts
            .iter()
            .filter(|p| p.x >= gx0 && p.x <= gx1)
            .map(|p| p.y)
            .collect();
        if in_ys.is_empty() {
            return None;
        }
        in_ys.sort_by(|a, b| a.total_cmp(b));
        let med_y = in_ys[in_ys.len() / 2];

        if med_y < -0.25 || med_y >= gy1 + 0.25 {
            return None;
        }
        let row = (med_y.floor() as isize).clamp(0, layout.rows as isize - 1) as usize;
        let row_center_y = row as f32 + 0.5;

        let mut sum_dev = 0.0f32;
        let mut in_corridor = 0usize;
        for &py in &in_ys {
            let dev = (py - row_center_y).abs();
            if dev > 0.85 {
                return None;
            }
            if dev <= 0.43 {
                in_corridor += 1;
            }
            sum_dev += dev;
        }
        let mean_dev = sum_dev / in_ys.len() as f32;
        if mean_dev > 0.34 || in_corridor * 100 < in_ys.len() * 60 {
            return None;
        }

        let clamped_min = min_x.max(gx0);
        let clamped_max = max_x.min(gx1);
        let mut cells = Vec::new();
        for col in 0..layout.cols {
            let left_edge = col as f32;
            let right_edge = left_edge + 1.0;
            let overlap = (clamped_max.min(right_edge) - clamped_min.max(left_edge)).max(0.0);
            if overlap >= 0.22 {
                cells.push((row, col));
            }
        }
        if cells.len() >= 2 {
            Some(cells)
        } else {
            None
        }
    } else {
        let min_y = first.y.min(last.y);
        let max_y = first.y.max(last.y);
        let travel_span = (max_y - min_y).max(0.05);
        let in_grid_y = (max_y.min(gy1) - min_y.max(gy0)).max(0.0);
        if in_grid_y < travel_span * 0.50 || in_grid_y < 0.80 {
            return None;
        }

        let mut in_xs: Vec<f32> = pts
            .iter()
            .filter(|p| p.y >= gy0 && p.y <= gy1)
            .map(|p| p.x)
            .collect();
        if in_xs.is_empty() {
            return None;
        }
        in_xs.sort_by(|a, b| a.total_cmp(b));
        let med_x = in_xs[in_xs.len() / 2];

        if med_x < -0.25 || med_x >= gx1 + 0.25 {
            return None;
        }
        let col = (med_x.floor() as isize).clamp(0, layout.cols as isize - 1) as usize;
        let col_center_x = col as f32 + 0.5;

        let mut sum_dev = 0.0f32;
        let mut in_corridor = 0usize;
        for &px in &in_xs {
            let dev = (px - col_center_x).abs();
            if dev > 0.85 {
                return None;
            }
            if dev <= 0.43 {
                in_corridor += 1;
            }
            sum_dev += dev;
        }
        let mean_dev = sum_dev / in_xs.len() as f32;
        if mean_dev > 0.34 || in_corridor * 100 < in_xs.len() * 60 {
            return None;
        }

        let clamped_min = min_y.max(gy0);
        let clamped_max = max_y.min(gy1);
        let mut cells = Vec::new();
        for row in 0..layout.rows {
            let top_edge = row as f32;
            let bottom_edge = top_edge + 1.0;
            let overlap = (clamped_max.min(bottom_edge) - clamped_min.max(top_edge)).max(0.0);
            if overlap >= 0.22 {
                cells.push((row, col));
            }
        }
        if cells.len() >= 2 {
            Some(cells)
        } else {
            None
        }
    }
}

type SingleCellSlash<'a> = (usize, usize, (f32, f32), (f32, f32), (f32, f32), &'a [StrokePoint]);

/// Checks if a grid-space `stroke` is a clean diagonal slash centered inside a single grid cell,
/// returning `(row, col, start, end, unit_dir, trimmed_points)` if so.
fn classify_single_cell_slash<'a>(
    stroke: &'a Stroke,
    layout: &PuzzleLayout,
) -> Option<SingleCellSlash<'a>> {
    let pts = trim_endpoint_hooks(&stroke.points, 0.18);
    if pts.len() < 2 {
        return None;
    }
    let first = *pts.first()?;
    let last = *pts.last()?;
    let dx = last.x - first.x;
    let dy = last.y - first.y;
    let dist = (dx * dx + dy * dy).sqrt();

    if !(0.22..=2.05).contains(&dist) {
        return None;
    }
    let total_len = polyline_length(pts);
    if total_len / dist > 1.48 {
        return None;
    }

    // Must be roughly diagonal (between 10 deg and 80 deg off axis).
    let angle_deg = dy.abs().atan2(dx.abs()).to_degrees();
    if !(10.0..=80.0).contains(&angle_deg) {
        return None;
    }

    let mid_x = 0.5 * (first.x + last.x);
    let mid_y = 0.5 * (first.y + last.y);
    let (row, col) = layout.grid_to_cell(mid_x, mid_y).or_else(|| {
        let mut counts: HashMap<(usize, usize), usize> = HashMap::new();
        for p in pts {
            if let Some(rc) = layout.grid_to_cell(p.x, p.y) {
                *counts.entry(rc).or_insert(0) += 1;
            }
        }
        counts.into_iter().max_by_key(|&(_, n)| n).map(|(rc, _)| rc)
    })?;

    // At least 65% of stroke points must lie within this cell (with 32% corner overshoot grace).
    let pad = 0.32f32;
    let x0 = col as f32 - pad;
    let x1 = (col + 1) as f32 + pad;
    let y0 = row as f32 - pad;
    let y1 = (row + 1) as f32 + pad;
    let inside = pts
        .iter()
        .filter(|p| p.x >= x0 && p.x <= x1 && p.y >= y0 && p.y <= y1)
        .count();
    if inside * 100 < pts.len() * 65 {
        return None;
    }

    Some((row, col, (first.x, first.y), (last.x, last.y), (dx / dist, dy / dist), pts))
}

#[allow(clippy::too_many_arguments)]
fn strokes_cross_in_cell(
    pts1: &[StrokePoint],
    pts2: &[StrokePoint],
    p1: (f32, f32),
    p2: (f32, f32),
    dir1: (f32, f32),
    q1: (f32, f32),
    q2: (f32, f32),
    dir2: (f32, f32),
    row: usize,
    col: usize,
) -> bool {
    let in_cell = |ix: f32, iy: f32, lo: f32, hi: f32| -> bool {
        let u = ix - col as f32;
        let v = iy - row as f32;
        (lo..=hi).contains(&u) && (lo..=hi).contains(&v)
    };

    // 1. Actual polyline segment intersections (handles curved quick slashes cleanly).
    for a in pts1.windows(2) {
        let a0 = (a[0].x, a[0].y);
        let a1 = (a[1].x, a[1].y);
        for b in pts2.windows(2) {
            let b0 = (b[0].x, b[0].y);
            let b1 = (b[1].x, b[1].y);
            if let Some((ix, iy)) = segments_intersect(a0, a1, b0, b1) {
                if in_cell(ix, iy, -0.04, 1.04) {
                    return true;
                }
            }
        }
    }

    // 2. Chord intersection fallback.
    if let Some((ix, iy)) = segments_intersect(p1, p2, q1, q2) {
        if in_cell(ix, iy, -0.04, 1.04) {
            return true;
        }
    }

    // 3. Gentle near-miss grace for brisk crosses that stop just shy of touching.
    let ext = 0.16f32;
    let ep1 = (p1.0 - dir1.0 * ext, p1.1 - dir1.1 * ext);
    let ep2 = (p2.0 + dir1.0 * ext, p2.1 + dir1.1 * ext);
    let eq1 = (q1.0 - dir2.0 * ext, q1.1 - dir2.1 * ext);
    let eq2 = (q2.0 + dir2.0 * ext, q2.1 + dir2.1 * ext);
    if let Some((ix, iy)) = segments_intersect(ep1, ep2, eq1, eq2) {
        if in_cell(ix, iy, 0.05, 0.95) {
            let mut min_d_sq = f32::INFINITY;
            for p in pts1 {
                for b in pts2.windows(2) {
                    let d = point_to_segment_dist_sq(p.x, p.y, b[0].x, b[0].y, b[1].x, b[1].y);
                    min_d_sq = min_d_sq.min(d);
                }
            }
            for q in pts2 {
                for a in pts1.windows(2) {
                    let d = point_to_segment_dist_sq(q.x, q.y, a[0].x, a[0].y, a[1].x, a[1].y);
                    min_d_sq = min_d_sq.min(d);
                }
            }
            if min_d_sq <= 0.14 * 0.14 {
                return true;
            }
        }
    }

    false
}

/// Detects when the user draws a second diagonal slash crossing an existing raw slash
/// inside the same cell -> cleanly snaps both into a single uniform `×`.
fn detect_single_cell_cross(
    stroke: &Stroke,
    layout: &PuzzleLayout,
    doc: &PuzzleDoc,
) -> Option<(usize, usize, u64)> {
    let (row, col, p1, p2, dir1, pts1) = classify_single_cell_slash(stroke, layout)?;

    // Inspect recent raw graphite strokes in reverse order.
    for existing in doc.strokes.iter().rev().take(24) {
        if existing.is_trial != stroke.is_trial {
            continue;
        }
        let Some((er, ec, q1, q2, dir2, pts2)) = classify_single_cell_slash(existing, layout) else {
            continue;
        };
        if er != row || ec != col {
            continue;
        }
        // Check crossing angle: reject near-parallel strokes (allows ~35 deg to ~145 deg).
        let abs_dot = (dir1.0 * dir2.0 + dir1.1 * dir2.1).abs();
        if abs_dot > 0.82 {
            continue;
        }
        if strokes_cross_in_cell(pts1, pts2, p1, p2, dir1, q1, q2, dir2, row, col) {
            return Some((row, col, existing.id));
        }
    }
    None
}
