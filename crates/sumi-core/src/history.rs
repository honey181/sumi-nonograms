use crate::layout::{PuzzleLayout, ScreenSize};
use crate::prefs::DesignStyle;
use crate::puzzle::{CellState, Puzzle};
use crate::stroke::Stroke;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// A single cell transition recorded for lossless Undo / Redo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellDelta {
    pub index: usize,
    pub before: CellState,
    pub after: CellState,
}

/// Atomic reversible document operation.
///
/// Notice how Undo-Snap works naturally: an auto-conversion pushes
/// `[AddRawStroke(s), ConvertStrokesToCells { removed: [s], cells }]`.
/// Pressing Undo once undoes the snap and restores the exact raw graphite stroke;
/// pressing Undo a second time erases the stroke itself.
#[derive(Debug, Clone)]
pub enum UndoAction {
    AddRawStroke(Stroke),
    ConvertStrokesToCells {
        removed_strokes: Vec<Stroke>,
        cells: Vec<CellDelta>,
    },
    EraseBatch {
        removed_strokes: Vec<Stroke>,
        cells: Vec<CellDelta>,
    },
    BrushPencilNotes {
        removed_strokes: Vec<Stroke>,
    },
    CommitTrial {
        promoted_stroke_ids: Vec<u64>,
        cells: Vec<CellDelta>,
        was_trial_active: bool,
    },
    DiscardTrial {
        removed_strokes: Vec<Stroke>,
        cells: Vec<CellDelta>,
        was_trial_active: bool,
    },
    ClearAll {
        removed_strokes: Vec<Stroke>,
        cells: Vec<CellDelta>,
        was_trial_active: bool,
        prev_solved: bool,
        prev_solved_recorded: bool,
        prev_elapsed_secs: u64,
        prev_checks_used: u32,
        prev_undos_used: u32,
        prev_trial_commits: u32,
    },
}

/// Persistent paper state of a single puzzle page (grid + every graphite pencil stroke).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PuzzleDoc {
    pub puzzle_id: String,
    pub width: usize,
    pub height: usize,
    pub cells: Vec<CellState>,
    pub strokes: Vec<Stroke>,
    pub trial_active: bool,
    pub solved: bool,
    /// True once the current solve has been logged to `StatsLedger`, preventing Undo from double-counting.
    #[serde(default)]
    pub solved_recorded: bool,
    pub next_stroke_id: u64,
    /// True once `strokes` are stored in orientation-independent canonical grid units.
    #[serde(default)]
    pub grid_space: bool,
    /// Cumulative active solving time in seconds (auto-paused on idle, sleep, menu, modal).
    #[serde(default)]
    pub elapsed_secs: u64,
    /// Number of times `Check Answer Key` was invoked on this sheet (`0` = Pure Solve).
    #[serde(default)]
    pub checks_used: u32,
    /// Number of Undo steps used on this sheet.
    #[serde(default)]
    pub undos_used: u32,
    /// Number of Pencil Trial branches committed on this sheet.
    #[serde(default)]
    pub trial_commits: u32,

    #[serde(skip)]
    pub undo_stack: Vec<UndoAction>,
    #[serde(skip)]
    pub redo_stack: Vec<UndoAction>,
}

impl PuzzleDoc {
    pub fn new(puzzle_id: impl Into<String>, width: usize, height: usize) -> Self {
        Self {
            puzzle_id: puzzle_id.into(),
            width,
            height,
            cells: vec![CellState::Empty; width * height],
            strokes: Vec::new(),
            trial_active: false,
            solved: false,
            solved_recorded: false,
            next_stroke_id: 1,
            grid_space: true,
            elapsed_secs: 0,
            checks_used: 0,
            undos_used: 0,
            trial_commits: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    /// Migrates a legacy Portrait pixel-space sheet (`grid_space == false`) into
    /// canonical grid-unit coordinates once on load, preserving 100% of existing freehand notes.
    pub fn ensure_grid_space(&mut self, puzzle: &Puzzle, legacy_style: DesignStyle) -> bool {
        if self.grid_space {
            return false;
        }
        if !self.strokes.is_empty() {
            let legacy_layout =
                PuzzleLayout::compute_for(puzzle, legacy_style, ScreenSize::PORTRAIT);
            for st in &mut self.strokes {
                for p in &mut st.points {
                    *p = legacy_layout.page_point_to_grid(*p);
                }
                st.recompute_bounds();
            }
        }
        self.grid_space = true;
        true
    }

    pub fn alloc_stroke_id(&mut self) -> u64 {
        let id = self.next_stroke_id;
        self.next_stroke_id += 1;
        id
    }

    pub fn cell(&self, row: usize, col: usize) -> CellState {
        self.cells[row * self.width + col]
    }

    pub fn cell_idx(&self, row: usize, col: usize) -> usize {
        row * self.width + col
    }

    pub fn filled_count(&self) -> usize {
        self.cells.iter().filter(|c| c.is_filled()).count()
    }

    pub fn has_any_progress(&self) -> bool {
        !self.strokes.is_empty() || self.cells.iter().any(|&c| c != CellState::Empty)
    }

    pub fn has_trial_marks(&self) -> bool {
        self.strokes.iter().any(|s| s.is_trial) || self.cells.iter().any(|c| c.is_trial())
    }

    pub fn has_trial_content(&self) -> bool {
        self.trial_active || self.has_trial_marks()
    }

    pub fn record_action(&mut self, action: UndoAction) {
        self.undo_stack.push(action);
        self.redo_stack.clear();
        // Keep undo history generous without unbounded memory growth on embedded hardware.
        if self.undo_stack.len() > 256 {
            self.undo_stack.remove(0);
        }
    }

    pub fn push_raw_stroke(&mut self, stroke: Stroke) {
        self.strokes.push(stroke.clone());
        self.record_action(UndoAction::AddRawStroke(stroke));
    }

    /// Commits a stroke whose cells were already live-snapped or snapped on pen-up,
    /// registering BOTH the raw stroke and the snap conversion so Undo-Snap works cleanly.
    pub fn record_snap_conversion(
        &mut self,
        raw_stroke: Stroke,
        extra_removed_ids: &[u64],
        cells: Vec<CellDelta>,
    ) {
        let mut removed = Vec::with_capacity(1 + extra_removed_ids.len());
        if !extra_removed_ids.is_empty() {
            let mut keep = Vec::with_capacity(self.strokes.len());
            for s in self.strokes.drain(..) {
                if extra_removed_ids.contains(&s.id) {
                    removed.push(s);
                } else {
                    keep.push(s);
                }
            }
            self.strokes = keep;
        }
        removed.push(raw_stroke.clone());

        // Apply final cell states cleanly.
        for d in &cells {
            self.cells[d.index] = d.after;
        }

        self.record_action(UndoAction::AddRawStroke(raw_stroke));
        self.record_action(UndoAction::ConvertStrokesToCells {
            removed_strokes: removed,
            cells,
        });
    }

    pub fn start_trial(&mut self) {
        self.trial_active = true;
    }

    pub fn commit_trial(&mut self) -> bool {
        if !self.has_trial_content() {
            return false;
        }
        let was_trial_active = self.trial_active;
        let mut promoted_stroke_ids = Vec::new();
        for s in &mut self.strokes {
            if s.is_trial {
                s.is_trial = false;
                promoted_stroke_ids.push(s.id);
            }
        }
        let mut cells = Vec::new();
        for (idx, c) in self.cells.iter_mut().enumerate() {
            let promoted = c.promote_trial();
            if promoted != *c {
                cells.push(CellDelta {
                    index: idx,
                    before: *c,
                    after: promoted,
                });
                *c = promoted;
            }
        }
        self.trial_active = false;
        self.trial_commits = self.trial_commits.saturating_add(1);
        self.record_action(UndoAction::CommitTrial {
            promoted_stroke_ids,
            cells,
            was_trial_active,
        });
        true
    }

    pub fn discard_trial(&mut self) -> bool {
        if !self.has_trial_content() {
            return false;
        }
        let was_trial_active = self.trial_active;
        let mut removed_strokes = Vec::new();
        let mut keep = Vec::with_capacity(self.strokes.len());
        for s in self.strokes.drain(..) {
            if s.is_trial {
                removed_strokes.push(s);
            } else {
                keep.push(s);
            }
        }
        self.strokes = keep;

        let mut cells = Vec::new();
        for (idx, c) in self.cells.iter_mut().enumerate() {
            if c.is_trial() {
                cells.push(CellDelta {
                    index: idx,
                    before: *c,
                    after: CellState::Empty,
                });
                *c = CellState::Empty;
            }
        }
        self.trial_active = false;
        self.record_action(UndoAction::DiscardTrial {
            removed_strokes,
            cells,
            was_trial_active,
        });
        true
    }

    /// Quietly wipes only freehand graphite strokes ("Brush away pencil dust"), leaving
    /// all solid black fills and clean X marks untouched.
    pub fn brush_pencil_notes(&mut self) -> bool {
        if self.strokes.is_empty() {
            return false;
        }
        let removed_strokes = std::mem::take(&mut self.strokes);
        self.record_action(UndoAction::BrushPencilNotes { removed_strokes });
        true
    }

    pub fn clear_all(&mut self) -> bool {
        if !self.has_any_progress()
            && !self.trial_active
            && !self.solved
            && !self.solved_recorded
            && self.elapsed_secs == 0
            && self.checks_used == 0
            && self.undos_used == 0
            && self.trial_commits == 0
        {
            return false;
        }
        let removed_strokes = std::mem::take(&mut self.strokes);
        let mut cells = Vec::new();
        for (idx, c) in self.cells.iter_mut().enumerate() {
            if *c != CellState::Empty {
                cells.push(CellDelta {
                    index: idx,
                    before: *c,
                    after: CellState::Empty,
                });
                *c = CellState::Empty;
            }
        }
        let was_trial_active = self.trial_active;
        let prev_solved = self.solved;
        let prev_solved_recorded = self.solved_recorded;
        let prev_elapsed_secs = self.elapsed_secs;
        let prev_checks_used = self.checks_used;
        let prev_undos_used = self.undos_used;
        let prev_trial_commits = self.trial_commits;
        self.trial_active = false;
        self.solved = false;
        self.solved_recorded = false;
        self.elapsed_secs = 0;
        self.checks_used = 0;
        self.undos_used = 0;
        self.trial_commits = 0;
        self.record_action(UndoAction::ClearAll {
            removed_strokes,
            cells,
            was_trial_active,
            prev_solved,
            prev_solved_recorded,
            prev_elapsed_secs,
            prev_checks_used,
            prev_undos_used,
            prev_trial_commits,
        });
        true
    }

    pub fn undo(&mut self) -> bool {
        let Some(action) = self.undo_stack.pop() else {
            return false;
        };
        match &action {
            UndoAction::AddRawStroke(stroke) => {
                self.strokes.retain(|s| s.id != stroke.id);
            }
            UndoAction::ConvertStrokesToCells {
                removed_strokes,
                cells,
            } => {
                for d in cells.iter().rev() {
                    self.cells[d.index] = d.before;
                }
                for s in removed_strokes {
                    self.strokes.push(s.clone());
                }
                self.strokes.sort_by_key(|s| s.id);
            }
            UndoAction::EraseBatch {
                removed_strokes,
                cells,
            } => {
                for d in cells.iter().rev() {
                    self.cells[d.index] = d.before;
                }
                for s in removed_strokes {
                    self.strokes.push(s.clone());
                }
                self.strokes.sort_by_key(|s| s.id);
            }
            UndoAction::BrushPencilNotes { removed_strokes } => {
                for s in removed_strokes {
                    self.strokes.push(s.clone());
                }
                self.strokes.sort_by_key(|s| s.id);
            }
            UndoAction::CommitTrial {
                promoted_stroke_ids,
                cells,
                was_trial_active,
            } => {
                for s in &mut self.strokes {
                    if promoted_stroke_ids.contains(&s.id) {
                        s.is_trial = true;
                    }
                }
                for d in cells.iter().rev() {
                    self.cells[d.index] = d.before;
                }
                self.trial_active = *was_trial_active;
                self.trial_commits = self.trial_commits.saturating_sub(1);
            }
            UndoAction::DiscardTrial {
                removed_strokes,
                cells,
                was_trial_active,
            } => {
                for s in removed_strokes {
                    self.strokes.push(s.clone());
                }
                self.strokes.sort_by_key(|s| s.id);
                for d in cells.iter().rev() {
                    self.cells[d.index] = d.before;
                }
                self.trial_active = *was_trial_active;
            }
            UndoAction::ClearAll {
                removed_strokes,
                cells,
                was_trial_active,
                prev_solved,
                prev_solved_recorded,
                prev_elapsed_secs,
                prev_checks_used,
                prev_undos_used,
                prev_trial_commits,
            } => {
                for s in removed_strokes {
                    self.strokes.push(s.clone());
                }
                self.strokes.sort_by_key(|s| s.id);
                for d in cells.iter().rev() {
                    self.cells[d.index] = d.before;
                }
                self.trial_active = *was_trial_active;
                self.solved = *prev_solved;
                self.solved_recorded = *prev_solved_recorded;
                self.elapsed_secs = *prev_elapsed_secs;
                self.checks_used = *prev_checks_used;
                self.undos_used = *prev_undos_used;
                self.trial_commits = *prev_trial_commits;
            }
        }
        self.undos_used = self.undos_used.saturating_add(1);
        self.redo_stack.push(action);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(action) = self.redo_stack.pop() else {
            return false;
        };
        match &action {
            UndoAction::AddRawStroke(stroke) => {
                self.strokes.push(stroke.clone());
                self.strokes.sort_by_key(|s| s.id);
            }
            UndoAction::ConvertStrokesToCells {
                removed_strokes,
                cells,
            } => {
                let ids: Vec<u64> = removed_strokes.iter().map(|s| s.id).collect();
                self.strokes.retain(|s| !ids.contains(&s.id));
                for d in cells {
                    self.cells[d.index] = d.after;
                }
            }
            UndoAction::EraseBatch {
                removed_strokes,
                cells,
            } => {
                let ids: Vec<u64> = removed_strokes.iter().map(|s| s.id).collect();
                self.strokes.retain(|s| !ids.contains(&s.id));
                for d in cells {
                    self.cells[d.index] = d.after;
                }
            }
            UndoAction::BrushPencilNotes { removed_strokes } => {
                let ids: Vec<u64> = removed_strokes.iter().map(|s| s.id).collect();
                self.strokes.retain(|s| !ids.contains(&s.id));
            }
            UndoAction::CommitTrial {
                promoted_stroke_ids,
                cells,
                ..
            } => {
                for s in &mut self.strokes {
                    if promoted_stroke_ids.contains(&s.id) {
                        s.is_trial = false;
                    }
                }
                for d in cells {
                    self.cells[d.index] = d.after;
                }
                self.trial_active = false;
                self.trial_commits = self.trial_commits.saturating_add(1);
            }
            UndoAction::DiscardTrial {
                removed_strokes,
                cells,
                ..
            } => {
                let ids: Vec<u64> = removed_strokes.iter().map(|s| s.id).collect();
                self.strokes.retain(|s| !ids.contains(&s.id));
                for d in cells {
                    self.cells[d.index] = d.after;
                }
                self.trial_active = false;
            }
            UndoAction::ClearAll {
                removed_strokes,
                cells,
                ..
            } => {
                let ids: Vec<u64> = removed_strokes.iter().map(|s| s.id).collect();
                self.strokes.retain(|s| !ids.contains(&s.id));
                for d in cells {
                    self.cells[d.index] = d.after;
                }
                self.trial_active = false;
                self.solved = false;
                self.solved_recorded = false;
                self.elapsed_secs = 0;
                self.checks_used = 0;
                self.undos_used = 0;
                self.trial_commits = 0;
            }
        }
        self.undo_stack.push(action);
        true
    }

    pub fn load_or_new(path: &Path, puzzle_id: &str, width: usize, height: usize) -> Self {
        if let Some((mut doc, _)) = crate::load_json_with_backup::<PuzzleDoc>(path) {
            if doc.width == width && doc.height == height && doc.cells.len() == width * height {
                doc.puzzle_id = puzzle_id.to_string();
                let mut max_id = doc.strokes.iter().map(|s| s.id).max().unwrap_or(0);
                for act in doc.undo_stack.iter().chain(doc.redo_stack.iter()) {
                    match act {
                        UndoAction::AddRawStroke(s) => max_id = max_id.max(s.id),
                        UndoAction::ConvertStrokesToCells { removed_strokes: v, .. }
                        | UndoAction::EraseBatch { removed_strokes: v, .. }
                        | UndoAction::BrushPencilNotes { removed_strokes: v }
                        | UndoAction::DiscardTrial { removed_strokes: v, .. }
                        | UndoAction::ClearAll { removed_strokes: v, .. } => {
                            if let Some(m) = v.iter().map(|s| s.id).max() {
                                max_id = max_id.max(m);
                            }
                        }
                        UndoAction::CommitTrial { .. } => {}
                    }
                }
                if doc.next_stroke_id <= max_id {
                    doc.next_stroke_id = max_id.saturating_add(1);
                }
                if doc.solved {
                    doc.solved_recorded = true;
                }
                return doc;
            }
        }
        Self::new(puzzle_id, width, height)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_string(self).map_err(std::io::Error::other)?;
        crate::write_atomic(path, json.as_bytes(), false)
    }

    pub fn save_durable(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_string(self).map_err(std::io::Error::other)?;
        crate::write_atomic_with_backup(path, json.as_bytes(), true)
    }
}
