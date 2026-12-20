use serde::{Deserialize, Serialize};

/// Maximum width or height accepted for `.non` puzzles so corrupted/enormous sideloaded files
/// cannot stall the line-logic solver or produce sub-pixel cells on E-Ink.
pub const MAX_NONOGRAM_DIM: usize = 100;

/// State of a single grid cell on the printed nonogram sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CellState {
    #[default]
    Empty,
    /// Solid black ink square (committed).
    Filled,
    /// Speculative filled square created during a Pencil Trial bookmark.
    TrialFilled,
    /// Uniform empty-marker cross (committed).
    Crossed,
    /// Speculative cross created during a Pencil Trial bookmark.
    TrialCrossed,
}

impl CellState {
    pub fn is_filled(self) -> bool {
        matches!(self, Self::Filled | Self::TrialFilled)
    }

    pub fn is_crossed(self) -> bool {
        matches!(self, Self::Crossed | Self::TrialCrossed)
    }

    pub fn is_trial(self) -> bool {
        matches!(self, Self::TrialFilled | Self::TrialCrossed)
    }

    pub fn promote_trial(self) -> Self {
        match self {
            Self::TrialFilled => Self::Filled,
            Self::TrialCrossed => Self::Crossed,
            other => other,
        }
    }
}

/// A verified monochrome nonogram puzzle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Puzzle {
    pub id: String,
    pub number: u32,
    pub title: String,
    pub author: String,
    /// Editorial difficulty rating in 1..=5.
    pub difficulty: u8,
    /// Optional community quality rating out of 5.0 (preserved from WebPBN).
    #[serde(default)]
    pub quality_rating: Option<f32>,
    /// Optional fine-grained difficulty rating out of 5.0 (preserved from WebPBN).
    #[serde(default)]
    pub diff_rating: Option<f32>,
    /// Unix timestamp (seconds) when added to the local library.
    #[serde(default)]
    pub added_at: u64,
    /// Optional subfolder shelf name detected from disk (`data/library/<folder>/...`).
    #[serde(default)]
    pub disk_folder: Option<String>,
    /// True for the built-in Starter Folio puzzles compiled into the app.
    #[serde(default)]
    pub built_in: bool,
    /// Optional origin URL recorded for online puzzles so deleted ones can be re-downloaded from History.
    #[serde(default)]
    pub source_url: Option<String>,
    pub width: usize,
    pub height: usize,
    pub row_clues: Vec<Vec<u16>>,
    pub col_clues: Vec<Vec<u16>>,
    /// Row-major solution grid (`true` = filled black square).
    pub solution: Vec<bool>,
}

impl Puzzle {
    /// Constructs a puzzle directly from an ASCII pixel pattern (`#` / `X` = black, `.` / ` ` = white)
    /// and automatically derives exact row and column clues.
    pub fn from_pattern(
        id: impl Into<String>,
        number: u32,
        title: impl Into<String>,
        author: impl Into<String>,
        difficulty: u8,
        rows: &[&str],
    ) -> Self {
        let height = rows.len();
        let width = rows.first().map(|r| r.chars().count()).unwrap_or(0);
        let mut solution = vec![false; width * height];
        for (r, line) in rows.iter().enumerate() {
            for (c, ch) in line.chars().enumerate() {
                if c < width {
                    solution[r * width + c] = matches!(ch, '#' | 'X' | '1' | '█');
                }
            }
        }
        let (row_clues, col_clues) = compute_clues(width, height, &solution);
        Self {
            id: id.into(),
            number,
            title: title.into(),
            author: author.into(),
            difficulty: difficulty.clamp(1, 5),
            quality_rating: Some(4.25),
            diff_rating: Some(difficulty.clamp(1, 5) as f32),
            added_at: 0,
            disk_folder: None,
            built_in: true,
            source_url: None,
            width,
            height,
            row_clues,
            col_clues,
            solution,
        }
    }

    /// Parses Steve Simpson's standard `.non` format (used by WebPBN and Sprunth/nonogram-db).
    pub fn parse_non(id: impl Into<String>, number: u32, text: &str) -> Result<Self, String> {
        Self::parse_non_with_options(id, number, text, false)
    }

    /// Parses `.non` with optional strict pure line-logic verification.
    pub fn parse_non_with_options(
        id: impl Into<String>,
        number: u32,
        text: &str,
        require_line_logic: bool,
    ) -> Result<Self, String> {
        Self::parse_non_internal(id, number, text, require_line_logic, true)
    }

    /// Parses a local `.non` file without running the DP line solver on startup when `goal` is absent.
    /// Call `ensure_solution_computed()` when the puzzle is opened.
    pub fn parse_non_lazy(id: impl Into<String>, number: u32, text: &str) -> Result<Self, String> {
        Self::parse_non_internal(id, number, text, false, false)
    }

    fn parse_non_internal(
        id: impl Into<String>,
        number: u32,
        text: &str,
        require_line_logic: bool,
        solve_missing_goal: bool,
    ) -> Result<Self, String> {
        let mut title = format!("Puzzle {}", number);
        let mut author = String::from("Archive");
        let mut width: Option<usize> = None;
        let mut height: Option<usize> = None;
        let mut row_clues: Vec<Vec<u16>> = Vec::new();
        let mut col_clues: Vec<Vec<u16>> = Vec::new();
        let mut goal: Option<String> = None;
        let mut color_defs = 0usize;

        #[derive(Clone, Copy)]
        enum Section {
            Header,
            Rows,
            Cols,
        }
        let mut section = Section::Header;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);

        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.eq_ignore_ascii_case("rows") {
                section = Section::Rows;
                continue;
            }
            if line.eq_ignore_ascii_case("columns") {
                section = Section::Cols;
                continue;
            }

            // If a section already collected its declared row/column count, or we encounter a
            // header metadata directive after `rows`/`columns` when dimensions were omitted,
            // return to Header so trailing metadata (`goal`, `copyright`, `license`, etc.) parses cleanly.
            if (matches!(section, Section::Rows)
                && (height.is_some_and(|h| row_clues.len() >= h) || is_non_header_keyword(line)))
                || (matches!(section, Section::Cols)
                    && (width.is_some_and(|w| col_clues.len() >= w)
                        || is_non_header_keyword(line)))
            {
                section = Section::Header;
            }

            match section {
                Section::Header => {
                    if let Some((key, rest)) = line.split_once(char::is_whitespace) {
                        let val = rest.trim();
                        if key.eq_ignore_ascii_case("title") {
                            title = val.trim_matches('"').to_string();
                        } else if key.eq_ignore_ascii_case("by") {
                            author = val.trim_matches('"').to_string();
                        } else if key.eq_ignore_ascii_case("width") {
                            width = val.parse().ok();
                        } else if key.eq_ignore_ascii_case("height") {
                            height = val.parse().ok();
                        } else if key.eq_ignore_ascii_case("goal") {
                            goal = Some(val.trim_matches('"').to_string());
                        } else if key.eq_ignore_ascii_case("color") {
                            color_defs += 1;
                        }
                    }
                }
                Section::Rows => {
                    row_clues.push(parse_clue_line(line)?);
                }
                Section::Cols => {
                    col_clues.push(parse_clue_line(line)?);
                }
            }
        }

        if color_defs > 2 {
            return Err("Multi-color .non puzzle (this app is monochrome black & white)".into());
        }

        let w = width.unwrap_or(col_clues.len());
        let h = height.unwrap_or(row_clues.len());
        let area = validate_nonogram_clues(w, h, &row_clues, &col_clues)?;

        let goal_bits: Option<Vec<bool>> = goal.and_then(|g| {
            let bits: Vec<bool> = g
                .chars()
                .filter(|c| *c == '0' || *c == '1')
                .map(|c| c == '1')
                .collect();
            if bits.len() != area {
                return None;
            }
            let valid_rows = (0..h).all(|r| {
                extract_runs((0..w).map(|c| bits[r * w + c])) == row_clues[r]
            });
            let valid_cols = valid_rows
                && (0..w).all(|c| {
                    extract_runs((0..h).map(|r| bits[r * w + c])) == col_clues[c]
                });
            valid_cols.then_some(bits)
        });

        let solution = if require_line_logic {
            solve_line_logic(w, h, &row_clues, &col_clues)
                .ok_or_else(|| "Requires lookahead/guessing (turn off Line-Logic in Filters to load)".to_string())?
        } else if let Some(bits) = goal_bits {
            bits
        } else if solve_missing_goal {
            solve_line_logic(w, h, &row_clues, &col_clues).unwrap_or_else(|| vec![false; area])
        } else {
            Vec::new()
        };

        let difficulty = estimate_difficulty(w, h);
        Ok(Self {
            id: id.into(),
            number,
            title,
            author,
            difficulty,
            quality_rating: None,
            diff_rating: Some(difficulty as f32),
            added_at: 0,
            disk_folder: None,
            built_in: false,
            source_url: None,
            width: w,
            height: h,
            row_clues,
            col_clues,
            solution,
        })
    }

    pub fn max_row_clue_len(&self) -> usize {
        self.row_clues.iter().map(|c| c.len()).max().unwrap_or(1)
    }

    pub fn max_col_clue_len(&self) -> usize {
        self.col_clues.iter().map(|c| c.len()).max().unwrap_or(1)
    }

    /// Checks whether the player's current grid matches every row and column clue
    /// (allowing any valid solution if one exists, as well as the canonical solution).
    pub fn is_grid_solved(&self, cells: &[CellState]) -> bool {
        if cells.len() != self.width * self.height {
            return false;
        }
        // Check rows against row clues.
        for r in 0..self.height {
            let runs = extract_runs((0..self.width).map(|c| cells[r * self.width + c].is_filled()));
            if runs != self.row_clues[r] {
                return false;
            }
        }
        // Check columns against col clues.
        for c in 0..self.width {
            let runs = extract_runs((0..self.height).map(|r| cells[r * self.width + c].is_filled()));
            if runs != self.col_clues[c] {
                return false;
            }
        }
        true
    }

    /// Lazily computes the line-logic solution once when a goal-less sideloaded `.non` puzzle is opened.
    pub fn ensure_solution_computed(&mut self) {
        let expected = self.width.saturating_mul(self.height);
        if self.solution.len() == expected || expected == 0 {
            return;
        }
        self.solution = solve_line_logic(self.width, self.height, &self.row_clues, &self.col_clues)
            .unwrap_or_else(|| vec![false; expected]);
    }

    /// True if a canonical solution mask is present (false only for lookahead puzzles loaded without a goal).
    pub fn has_answer_key(&self) -> bool {
        let expected = self.width.saturating_mul(self.height);
        self.solution.len() == expected
            && (self.solution.iter().any(|&b| b) || self.row_clues.iter().all(|r| r.is_empty()))
    }

    /// Compares player's filled/crossed marks against the canonical solution (used ONLY when
    /// the user explicitly opens "Check Answer Key"). Returns (wrong_filled, missing_filled).
    pub fn check_against_answer_key(&self, cells: &[CellState]) -> (usize, usize) {
        let mut wrong = 0;
        let mut missing = 0;
        for (idx, &sol) in self.solution.iter().enumerate() {
            let filled = cells.get(idx).map(|c| c.is_filled()).unwrap_or(false);
            if filled && !sol {
                wrong += 1;
            } else if !filled && sol {
                missing += 1;
            }
        }
        (wrong, missing)
    }
}

/// Validates nonogram dimensions, clue array lengths, area overflow, and minimum clue spans.
/// Shared across `.non`, WebPBN XML, and Hanjie-Star HTML parsers.
pub fn validate_nonogram_clues(
    width: usize,
    height: usize,
    row_clues: &[Vec<u16>],
    col_clues: &[Vec<u16>],
) -> Result<usize, String> {
    if width == 0
        || height == 0
        || width > MAX_NONOGRAM_DIM
        || height > MAX_NONOGRAM_DIM
        || row_clues.len() != height
        || col_clues.len() != width
    {
        return Err(format!(
            "Invalid puzzle dimensions ({}x{}, max {}) or clue count",
            width, height, MAX_NONOGRAM_DIM
        ));
    }
    let area = width
        .checked_mul(height)
        .ok_or_else(|| "Invalid puzzle dimensions".to_string())?;
    for clues in row_clues {
        let min_span = clues
            .iter()
            .map(|&n| n as usize)
            .sum::<usize>()
            .saturating_add(clues.len().saturating_sub(1));
        if min_span > width {
            return Err("Row clue exceeds grid width".into());
        }
    }
    for clues in col_clues {
        let min_span = clues
            .iter()
            .map(|&n| n as usize)
            .sum::<usize>()
            .saturating_add(clues.len().saturating_sub(1));
        if min_span > height {
            return Err("Column clue exceeds grid height".into());
        }
    }
    Ok(area)
}

fn is_non_header_keyword(line: &str) -> bool {
    let Some((key, _)) = line.split_once(char::is_whitespace) else {
        return false;
    };
    key.eq_ignore_ascii_case("title")
        || key.eq_ignore_ascii_case("by")
        || key.eq_ignore_ascii_case("copyright")
        || key.eq_ignore_ascii_case("catalogue")
        || key.eq_ignore_ascii_case("license")
        || key.eq_ignore_ascii_case("width")
        || key.eq_ignore_ascii_case("height")
        || key.eq_ignore_ascii_case("goal")
        || key.eq_ignore_ascii_case("color")
}

fn parse_clue_line(line: &str) -> Result<Vec<u16>, String> {
    let nums: Result<Vec<u16>, _> = line
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<u16>())
        .collect();
    let mut clues = nums.map_err(|e| format!("Bad clue number: {}", e))?;
    clues.retain(|&n| n > 0);
    Ok(clues)
}

fn estimate_difficulty(w: usize, h: usize) -> u8 {
    let area = w * h;
    match area {
        0..=36 => 1,
        37..=110 => 2,
        111..=240 => 3,
        241..=450 => 4,
        _ => 5,
    }
}

pub fn extract_runs(iter: impl Iterator<Item = bool>) -> Vec<u16> {
    let mut runs = Vec::new();
    let mut cur = 0u16;
    for filled in iter {
        if filled {
            cur += 1;
        } else if cur > 0 {
            runs.push(cur);
            cur = 0;
        }
    }
    if cur > 0 {
        runs.push(cur);
    }
    runs
}

pub fn compute_clues(width: usize, height: usize, grid: &[bool]) -> (Vec<Vec<u16>>, Vec<Vec<u16>>) {
    let row_clues = (0..height)
        .map(|r| extract_runs((0..width).map(|c| grid[r * width + c])))
        .collect();
    let col_clues = (0..width)
        .map(|c| extract_runs((0..height).map(|r| grid[r * width + c])))
        .collect();
    (row_clues, col_clues)
}

struct DeduceScratch {
    def_filled: Vec<usize>,
    def_empty: Vec<usize>,
    can_suffix: Vec<bool>,
    reachable: Vec<bool>,
    may_empty: Vec<bool>,
    filled_diff: Vec<i32>,
    out: Vec<u8>,
}

impl DeduceScratch {
    fn new() -> Self {
        Self {
            def_filled: Vec::new(),
            def_empty: Vec::new(),
            can_suffix: Vec::new(),
            reachable: Vec::new(),
            may_empty: Vec::new(),
            filled_diff: Vec::new(),
            out: Vec::new(),
        }
    }
}

/// Deterministic pure line-logic solver (no guessing / backtracking!).
/// Returns `Some(solution)` ONLY if the puzzle is 100% uniquely solvable by standard
/// human line-by-line deduction. Used to curate and verify every bundled puzzle!
pub fn solve_line_logic(
    width: usize,
    height: usize,
    row_clues: &[Vec<u16>],
    col_clues: &[Vec<u16>],
) -> Option<Vec<bool>> {
    // 0 = unknown, 1 = empty, 2 = filled
    let mut board = vec![0u8; width * height];
    let mut dirty_rows = vec![true; height];
    let mut dirty_cols = vec![true; width];
    let mut line_buf = vec![0u8; width.max(height)];
    let mut scratch = DeduceScratch::new();
    let mut changed = true;

    while changed {
        changed = false;
        // Deduce only dirty rows
        for r in 0..height {
            if !dirty_rows[r] {
                continue;
            }
            dirty_rows[r] = false;
            let row_start = r * width;
            line_buf[..width].copy_from_slice(&board[row_start..row_start + width]);
            let deduced = deduce_line_with_scratch(&line_buf[..width], &row_clues[r], &mut scratch)?;
            for c in 0..width {
                if deduced[c] != 0 && board[row_start + c] == 0 {
                    board[row_start + c] = deduced[c];
                    dirty_cols[c] = true;
                    changed = true;
                }
            }
        }
        // Deduce only dirty columns
        for c in 0..width {
            if !dirty_cols[c] {
                continue;
            }
            dirty_cols[c] = false;
            for r in 0..height {
                line_buf[r] = board[r * width + c];
            }
            let deduced = deduce_line_with_scratch(&line_buf[..height], &col_clues[c], &mut scratch)?;
            for r in 0..height {
                if deduced[r] != 0 && board[r * width + c] == 0 {
                    board[r * width + c] = deduced[r];
                    dirty_rows[r] = true;
                    changed = true;
                }
            }
        }
    }

    if board.contains(&0) {
        return None;
    }
    Some(board.into_iter().map(|v| v == 2).collect())
}

/// Exact DP line deducer using reusable flat scratch buffers: computes every cell forced
/// to be Filled (2) or Empty (1) across all valid placements of `clues` consistent with `line`.
fn deduce_line_with_scratch<'a>(
    line: &[u8],
    clues: &[u16],
    sc: &'a mut DeduceScratch,
) -> Option<&'a [u8]> {
    let n = line.len();
    let k = clues.len();

    sc.def_filled.resize(n + 1, 0);
    sc.def_empty.resize(n + 1, 0);
    sc.def_filled[0] = 0;
    sc.def_empty[0] = 0;
    for i in 0..n {
        sc.def_filled[i + 1] = sc.def_filled[i] + usize::from(line[i] == 2);
        sc.def_empty[i + 1] = sc.def_empty[i] + usize::from(line[i] == 1);
    }

    let def_filled = &sc.def_filled;
    let def_empty = &sc.def_empty;
    let can_be_empty = |l: usize, r: usize| def_filled[r] == def_filled[l];
    let can_be_filled = |l: usize, r: usize| def_empty[r] == def_empty[l];

    if k == 0 {
        return if can_be_empty(0, n) {
            sc.out.clear();
            sc.out.resize(n, 1);
            Some(&sc.out)
        } else {
            None
        };
    }

    let stride = n + 2;
    let total_states = (k + 1) * stride;
    sc.can_suffix.clear();
    sc.can_suffix.resize(total_states, false);
    let base_k = k * stride;
    for pos in 0..=n {
        sc.can_suffix[base_k + pos] = can_be_empty(pos, n);
    }
    sc.can_suffix[base_k + n + 1] = true;

    for j in (0..k).rev() {
        let len = clues[j] as usize;
        let row = j * stride;
        let next_row = (j + 1) * stride;
        for pos in (0..=n).rev() {
            let mut ok = pos < n && line[pos] != 2 && sc.can_suffix[row + pos + 1];
            if !ok && pos + len <= n && can_be_filled(pos, pos + len) {
                if pos + len == n {
                    ok = j + 1 == k;
                } else if line[pos + len] != 2 {
                    ok = sc.can_suffix[next_row + pos + len + 1];
                }
            }
            sc.can_suffix[row + pos] = ok;
        }
    }

    if !sc.can_suffix[0] {
        return None;
    }

    sc.reachable.clear();
    sc.reachable.resize(total_states, false);
    sc.reachable[0] = true;

    sc.may_empty.clear();
    sc.may_empty.resize(n, false);
    sc.filled_diff.clear();
    sc.filled_diff.resize(n + 1, 0);

    for j in 0..=k {
        let row = j * stride;
        for pos in 0..=n {
            if !sc.reachable[row + pos] || !sc.can_suffix[row + pos] {
                continue;
            }
            if j == k {
                for item in sc.may_empty.iter_mut().take(n).skip(pos) {
                    *item = true;
                }
                continue;
            }
            if pos < n && line[pos] != 2 && sc.can_suffix[row + pos + 1] {
                sc.may_empty[pos] = true;
                sc.reachable[row + pos + 1] = true;
            }
            let len = clues[j] as usize;
            if pos + len <= n && can_be_filled(pos, pos + len) {
                if pos + len == n {
                    if j + 1 == k {
                        sc.filled_diff[pos] += 1;
                        sc.filled_diff[pos + len] -= 1;
                    }
                } else if line[pos + len] != 2
                    && sc.can_suffix[(j + 1) * stride + pos + len + 1]
                {
                    sc.filled_diff[pos] += 1;
                    sc.filled_diff[pos + len] -= 1;
                    sc.may_empty[pos + len] = true;
                    sc.reachable[(j + 1) * stride + pos + len + 1] = true;
                }
            }
        }
    }

    sc.out.clear();
    sc.out.resize(n, 0);
    let mut cur_filled = 0i32;
    for i in 0..n {
        cur_filled += sc.filled_diff[i];
        let can_f = cur_filled > 0;
        let can_e = sc.may_empty[i];
        sc.out[i] = match (can_f, can_e) {
            (true, false) => 2,
            (false, true) => 1,
            (true, true) => 0,
            (false, false) => return None,
        };
    }
    Some(&sc.out)
}

/// Built-in starter puzzles (all verified line-logic solvable by `cargo test`).
/// Every puzzle below is verified by `cargo test` against `solve_line_logic`.
pub fn starter_folio() -> Vec<Puzzle> {
    vec![
        // No. 01 — 5x5 Warmup: Morning Cup
        Puzzle::from_pattern(
            "issue01-01",
            1,
            "Morning Cup",
            "Sumi",
            1,
            &[
                ".###.",
                "#####",
                "####.",
                "#####",
                ".###.",
            ],
        ),
        // No. 02 — 10x10: Paper Lantern
        Puzzle::from_pattern(
            "issue01-02",
            2,
            "Paper Lantern",
            "Sumi",
            2,
            &[
                "....##....",
                "...####...",
                "..######..",
                ".########.",
                ".##.##.##.",
                ".########.",
                ".##.##.##.",
                "..######..",
                "...####...",
                "....##....",
            ],
        ),
        // No. 03 — 10x10: Espresso Pot (Moka)
        Puzzle::from_pattern(
            "issue01-03",
            3,
            "Moka Pot",
            "Sumi",
            2,
            &[
                "...####...",
                "....##....",
                "..######..",
                ".########.",
                ".######.##",
                "..#####..#",
                "...####.##",
                "..######..",
                ".########.",
                ".########.",
            ],
        ),
        // No. 04 — 10x10: Harbor Anchor
        Puzzle::from_pattern(
            "issue01-04",
            4,
            "Harbor Anchor",
            "Sumi",
            2,
            &[
                "...####...",
                "..##..##..",
                "...####...",
                ".########.",
                "....##....",
                "....##....",
                "##..##..##",
                "###.##.###",
                ".########.",
                "...####...",
            ],
        ),
        // No. 05 — 15x15: Torii Gate
        Puzzle::from_pattern(
            "issue01-05",
            5,
            "Shrine Torii",
            "Sumi",
            3,
            &[
                "##...........##",
                "###############",
                ".#############.",
                "...##..#..##...",
                ".#############.",
                "...##.....##...",
                "...##.....##...",
                "...##.....##...",
                "...##.....##...",
                "...##.....##...",
                "...##.....##...",
                "...##.....##...",
                "..####...####..",
                "..####...####..",
                "###############",
            ],
        ),
        // No. 06 — 15x15: Fountain Nib
        Puzzle::from_pattern(
            "issue01-06",
            6,
            "Fountain Nib",
            "Sumi",
            3,
            &[
                ".......#.......",
                "......###......",
                ".....#####.....",
                "....###.###....",
                "...####.####...",
                "..#####.#####..",
                ".#####...#####.",
                ".#####...#####.",
                "..#####.#####..",
                "...#########...",
                "....#######....",
                "....#######....",
                "...#########...",
                "...#########...",
                "....#######....",
            ],
        ),
        // No. 07 — 15x15: Hourglass
        Puzzle::from_pattern(
            "issue01-07",
            7,
            "Desk Hourglass",
            "Sumi",
            3,
            &[
                ".#############.",
                ".#############.",
                "..##.......##..",
                "..###########..",
                "...#########...",
                "....#######....",
                ".....#####.....",
                "......###......",
                ".....##.##.....",
                "....##.#.##....",
                "...##..#..##...",
                "..##..###..##..",
                "..###########..",
                ".#############.",
                ".#############.",
            ],
        ),
        // No. 08 — 20x20: Mt. Fuji & Pines (great for testing zoom + batch shading!)
        Puzzle::from_pattern(
            "issue01-08",
            8,
            "Fuji at Dawn",
            "Sumi",
            4,
            &[
                "................###.",
                "...............#####",
                "...............#####",
                "................###.",
                "........####........",
                ".......######.......",
                "......###..###......",
                ".....####..####.....",
                "....############....",
                "...##############...",
                "..################..",
                ".##################.",
                "####################",
                "####################",
                "....................",
                ".####..######..####.",
                "....................",
                "...######..######...",
                "....................",
                "#####..######..#####",
            ],
        ),
    ]
}
