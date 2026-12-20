use crate::history::PuzzleDoc;
use crate::prefs::ClockMode;
use crate::puzzle::Puzzle;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Idle auto-pause threshold: stops ticking active solve time after 90 seconds of zero input.
pub const IDLE_AUTO_PAUSE_MS: u64 = 90_000;

/// Battery threshold at or below which the indicator turns alert red, overrides hidden mode,
/// and triggers a durable flush of active progress.
pub const LOW_BATTERY_PERCENT: u8 = 10;

/// Hardware battery telemetry (read from Kobo `/sys/class/power_supply/*` or simulated on desktop).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryStatus {
    pub percent: u8,
    pub charging: bool,
}

impl BatteryStatus {
    pub fn is_low(self) -> bool {
        !self.charging && self.percent <= LOW_BATTERY_PERCENT
    }
}

/// Local wall-clock date & time (Windows `GetLocalTime`, Kobo `localtime_r` via C shim, or UTC fallback).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    /// `0` = Sunday .. `6` = Saturday.
    pub weekday: u8,
}

impl LocalDateTime {
    #[cfg(windows)]
    pub fn now() -> Self {
        #[repr(C)]
        struct SystemTimeWin {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            milliseconds: u16,
        }
        extern "system" {
            fn GetLocalTime(lp_system_time: *mut SystemTimeWin);
        }
        let mut st = SystemTimeWin {
            year: 2026,
            month: 1,
            day_of_week: 4,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
            milliseconds: 0,
        };
        unsafe { GetLocalTime(&mut st) };
        Self {
            year: st.year as i32,
            month: (st.month as u8).clamp(1, 12),
            day: (st.day as u8).clamp(1, 31),
            hour: (st.hour as u8).min(23),
            minute: (st.minute as u8).min(59),
            second: (st.second as u8).min(59),
            weekday: (st.day_of_week as u8).min(6),
        }
    }

    #[cfg(not(windows))]
    pub fn now() -> Self {
        let secs = unix_now_secs() as i64;
        Self::from_unix_utc(secs)
    }

    pub fn from_ymd_hms(year: i32, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> Self {
        let days = days_from_civil(year, month.clamp(1, 12), day.clamp(1, 31));
        let (_, _, _, weekday) = civil_from_days(days);
        Self {
            year,
            month: month.clamp(1, 12),
            day: day.clamp(1, 31),
            hour: hour.min(23),
            minute: minute.min(59),
            second: second.min(59),
            weekday,
        }
    }

    pub fn from_unix_utc(secs: i64) -> Self {
        let days = secs.div_euclid(86_400);
        let sod = secs.rem_euclid(86_400) as u32;
        let (year, month, day, weekday) = civil_from_days(days);
        Self {
            year,
            month,
            day,
            hour: (sod / 3600) as u8,
            minute: ((sod % 3600) / 60) as u8,
            second: (sod % 60) as u8,
            weekday,
        }
    }

    pub fn date_key(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    pub fn days_since_epoch(&self) -> i64 {
        days_from_civil(self.year, self.month, self.day)
    }

    /// Packs date + hour + minute into a monotonic key for O(1) minute-boundary E-Ink refresh checks.
    pub fn minute_key(&self) -> i64 {
        self.days_since_epoch() * 1440 + self.hour as i64 * 60 + self.minute as i64
    }

    pub fn format_clock(&self, mode: ClockMode) -> Option<String> {
        match mode {
            ClockMode::Off => None,
            ClockMode::H24 => Some(format!("{:02}:{:02}", self.hour, self.minute)),
            ClockMode::H12 => {
                let (h12, suffix) = match self.hour {
                    0 => (12, "AM"),
                    1..=11 => (self.hour, "AM"),
                    12 => (12, "PM"),
                    h => (h - 12, "PM"),
                };
                Some(format!("{}:{:02} {}", h12, self.minute, suffix))
            }
        }
    }
}

pub fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Howard Hinnant's exact civil-date -> days-since-1970-01-01 conversion.
pub fn days_from_civil(year: i32, month: u8, day: u8) -> i64 {
    let y = year as i64 - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = month as i64;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Howard Hinnant's exact days-since-1970-01-01 -> `(year, month, day, weekday 0=Sun..6=Sat)`.
pub fn civil_from_days(z: i64) -> (i32, u8, u8, u8) {
    let weekday = (z + 4).rem_euclid(7) as u8;
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = (y + i64::from(m <= 2)) as i32;
    (year, m as u8, d as u8, weekday)
}

pub fn parse_date_key(key: &str) -> Option<i64> {
    let mut it = key.split('-');
    let y: i32 = it.next()?.parse().ok()?;
    let m: u8 = it.next()?.parse().ok()?;
    let d: u8 = it.next()?.parse().ok()?;
    if it.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let days = days_from_civil(y, m, d);
    let (ry, rm, rd, _) = civil_from_days(days);
    (ry == y && rm == m && rd == d).then_some(days)
}

pub fn format_date_key(days: i64) -> String {
    let (y, m, d, _) = civil_from_days(days);
    format!("{:04}-{:02}-{:02}", y, m, d)
}

/// Exact `MM:SS` or `H:MM:SS` formatter for `PUZZLE SOLVED`, `Puzzle Info`, and `Statistics`.
pub fn format_duration_exact(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{}:{:02}:{:02}", h, m, s)
    } else {
        format!("{:02}:{:02}", m, s)
    }
}

/// Quiet minute-resolution formatter for the live E-Ink puzzle bar (zero per-second flicker!).
pub fn format_duration_quiet(secs: u64) -> String {
    let total_mins = secs / 60;
    if total_mins >= 60 {
        format!("{}h {:02}m", total_mins / 60, total_mins % 60)
    } else {
        format!("{}m", total_mins)
    }
}

/// Compact summary duration for KPI cards (`14h 22m`, `42m`, `0m`).
pub fn format_duration_kpi(secs: u64) -> String {
    if secs < 60 {
        if secs == 0 {
            "0m".into()
        } else {
            format!("{}s", secs)
        }
    } else {
        format_duration_quiet(secs)
    }
}

/// Puzzle grid size bands matching the library size buckets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SizeBand {
    Small,
    Medium,
    Classic,
    Large,
    ExtraLarge,
}

impl SizeBand {
    pub const ALL: [Self; 5] = [
        Self::Small,
        Self::Medium,
        Self::Classic,
        Self::Large,
        Self::ExtraLarge,
    ];

    pub fn from_dims(width: usize, height: usize) -> Self {
        match width.saturating_mul(height) {
            0..=100 => Self::Small,
            101..=225 => Self::Medium,
            226..=400 => Self::Classic,
            401..=625 => Self::Large,
            _ => Self::ExtraLarge,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Small => "<= 10×10",
            Self::Medium => "11×11 – 15×15",
            Self::Classic => "16×16 – 20×20",
            Self::Large => "21×21 – 25×25",
            Self::ExtraLarge => "26×26+",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Small => "<=10×10",
            Self::Medium => "11–15",
            Self::Classic => "16–20",
            Self::Large => "21–25",
            Self::ExtraLarge => "26+",
        }
    }
}

/// Scope toggle on the Statistics screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatsScope {
    AllTime,
    Last30Days,
    History,
}

impl StatsScope {
    pub const ALL: [Self; 3] = [Self::AllTime, Self::Last30Days, Self::History];

    pub fn label(self) -> &'static str {
        match self {
            Self::AllTime => "All Time",
            Self::Last30Days => "30 Days",
            Self::History => "History",
        }
    }
}

/// Immediate celebration metadata captured when completing a puzzle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SolveOutcome {
    pub elapsed_secs: u64,
    pub pure_solve: bool,
    pub new_best: bool,
}

/// Permanent completion record keyed by canonical `puzzle_id`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SolveRecord {
    pub puzzle_id: String,
    pub title: String,
    pub width: usize,
    pub height: usize,
    pub difficulty: u8,
    pub source: String,
    pub first_solved_at: u64,
    pub last_solved_at: u64,
    pub last_solved_date: String,
    pub first_solve_secs: u64,
    pub best_solve_secs: u64,
    pub last_solve_secs: u64,
    pub solve_count: u32,
    pub pure_solve: bool,
    pub last_pure: bool,
    pub filled_squares: u32,
    pub source_url: Option<String>,
}

impl Default for SolveRecord {
    fn default() -> Self {
        Self {
            puzzle_id: String::new(),
            title: String::new(),
            width: 0,
            height: 0,
            difficulty: 1,
            source: String::new(),
            first_solved_at: 0,
            last_solved_at: 0,
            last_solved_date: String::new(),
            first_solve_secs: 0,
            best_solve_secs: 0,
            last_solve_secs: 0,
            solve_count: 0,
            pure_solve: false,
            last_pure: false,
            filled_squares: 0,
            source_url: None,
        }
    }
}

/// Aggregated daily solving telemetry keyed by `"YYYY-MM-DD"`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DailyStats {
    pub puzzles_solved: u32,
    pub active_secs: u64,
    pub squares_filled: u32,
}

/// Permanent statistics ledger saved atomically to `data/stats.json`,
/// decoupled from `sheets/` so removing completed puzzles from the library never erases your record.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StatsLedger {
    pub records: HashMap<String, SolveRecord>,
    pub daily: BTreeMap<String, DailyStats>,
}

#[derive(Debug, Clone)]
pub struct BandStatRow {
    pub band: SizeBand,
    pub solved: u32,
    pub avg_secs: Option<u64>,
    pub best_secs: Option<u64>,
    pub pace_per_100_secs: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct ActivityDay {
    pub date_key: String,
    pub puzzles_solved: u32,
    pub active_secs: u64,
    pub is_future: bool,
}

#[derive(Debug, Clone)]
pub struct StatsSummary {
    pub unique_solved: u32,
    pub total_completions: u32,
    pub total_active_secs: u64,
    /// Mean solve duration across completed timed puzzles in scope (never inflated by unfinished work).
    pub solved_avg_secs: Option<u64>,
    pub pure_count: u32,
    pub pure_pct: u32,
    pub active_days: u32,
    pub current_streak: u32,
    pub longest_streak: u32,
    pub total_squares_filled: u64,
    pub band_rows: Vec<BandStatRow>,
    /// 84 days (12 weeks × 7 days Mon..Sun) ending on the week containing `today`.
    pub activity_84: Vec<ActivityDay>,
    pub recent_solves: Vec<SolveRecord>,
}

impl StatsLedger {
    pub fn load_or_default(path: &Path) -> Self {
        crate::load_json_with_backup::<Self>(path)
            .map(|(s, _)| s)
            .unwrap_or_default()
    }

    pub fn save_durable(&self, path: &Path) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = crate::write_atomic_with_backup(path, json.as_bytes(), true);
        }
    }

    pub fn clear(&mut self) {
        self.records.clear();
        self.daily.clear();
    }

    pub fn add_active_seconds(&mut self, date_key: &str, secs: u64) {
        if secs == 0 {
            return;
        }
        let entry = self.daily.entry(date_key.to_string()).or_default();
        entry.active_secs = entry.active_secs.saturating_add(secs);
    }

    /// Records a puzzle completion, deduplicating unique solves while updating personal bests & daily totals.
    pub fn record_solve(
        &mut self,
        puzzle: &Puzzle,
        doc: &PuzzleDoc,
        now_unix: u64,
        date_key: &str,
    ) -> SolveOutcome {
        let elapsed = doc.elapsed_secs;
        let is_pure = doc.checks_used == 0;
        let filled_squares = doc.filled_count() as u32;
        let band = SizeBand::from_dims(puzzle.width, puzzle.height);

        // Determine if this timed solve beats all prior timed records in the same SizeBand!
        let prev_band_best = self
            .records
            .values()
            .filter(|r| SizeBand::from_dims(r.width, r.height) == band && r.best_solve_secs > 0)
            .map(|r| r.best_solve_secs)
            .min();
        let new_best = elapsed > 0 && prev_band_best.is_some_and(|b| elapsed < b);

        let src_label = source_label_for(puzzle);
        match self.records.get_mut(&puzzle.id) {
            Some(rec) => {
                rec.title = puzzle.title.clone();
                rec.last_solved_at = now_unix;
                rec.last_solved_date = date_key.to_string();
                rec.last_solve_secs = elapsed;
                rec.solve_count = rec.solve_count.saturating_add(1);
                if elapsed > 0 && (rec.best_solve_secs == 0 || elapsed < rec.best_solve_secs) {
                    rec.best_solve_secs = elapsed;
                }
                rec.pure_solve |= is_pure;
                rec.last_pure = is_pure;
                rec.filled_squares = filled_squares.max(rec.filled_squares);
                if rec.source_url.is_none() && puzzle.source_url.is_some() {
                    rec.source_url = puzzle.source_url.clone();
                }
            }
            None => {
                self.records.insert(
                    puzzle.id.clone(),
                    SolveRecord {
                        puzzle_id: puzzle.id.clone(),
                        title: puzzle.title.clone(),
                        width: puzzle.width,
                        height: puzzle.height,
                        difficulty: puzzle.difficulty,
                        source: src_label,
                        first_solved_at: now_unix,
                        last_solved_at: now_unix,
                        last_solved_date: date_key.to_string(),
                        first_solve_secs: elapsed,
                        best_solve_secs: elapsed,
                        last_solve_secs: elapsed,
                        solve_count: 1,
                        pure_solve: is_pure,
                        last_pure: is_pure,
                        filled_squares,
                        source_url: puzzle.source_url.clone(),
                    },
                );
            }
        }

        let day = self.daily.entry(date_key.to_string()).or_default();
        day.puzzles_solved = day.puzzles_solved.saturating_add(1);
        day.squares_filled = day.squares_filled.saturating_add(filled_squares);

        SolveOutcome {
            elapsed_secs: elapsed,
            pure_solve: is_pure,
            new_best,
        }
    }

    pub fn all_records_newest_first(&self) -> Vec<SolveRecord> {
        let mut recs: Vec<SolveRecord> = self.records.values().cloned().collect();
        recs.sort_by(|a, b| {
            b.last_solved_at
                .cmp(&a.last_solved_at)
                .then_with(|| a.puzzle_id.cmp(&b.puzzle_id))
        });
        recs
    }

    pub fn summarize(&self, scope: StatsScope, today: &LocalDateTime) -> StatsSummary {
        let today_days = today.days_since_epoch();
        let min_day = match scope {
            StatsScope::AllTime | StatsScope::History => i64::MIN,
            StatsScope::Last30Days => today_days - 29,
        };

        let mut scoped_records: Vec<&SolveRecord> = self
            .records
            .values()
            .filter(|r| match scope {
                StatsScope::AllTime | StatsScope::History => true,
                StatsScope::Last30Days => parse_date_key(&r.last_solved_date)
                    .map(|d| d >= min_day && d <= today_days)
                    .unwrap_or(false),
            })
            .collect();
        scoped_records.sort_by(|a, b| {
            b.last_solved_at
                .cmp(&a.last_solved_at)
                .then_with(|| a.puzzle_id.cmp(&b.puzzle_id))
        });

        let unique_solved = scoped_records.len() as u32;
        let pure_count = scoped_records.iter().filter(|r| r.pure_solve).count() as u32;
        let pure_pct = (pure_count * 100 + unique_solved / 2)
            .checked_div(unique_solved)
            .unwrap_or(0);

        // Daily totals & active days within scope
        let mut total_active_secs = 0u64;
        let mut total_squares_filled = 0u64;
        let mut daily_completions_scoped = 0u32;
        let mut active_days_scoped = 0u32;
        let mut all_active_day_nums: Vec<i64> = Vec::new();

        for (k, d) in &self.daily {
            let Some(day_num) = parse_date_key(k) else {
                continue;
            };
            let is_active = d.puzzles_solved > 0 || d.active_secs >= 30;
            if is_active {
                all_active_day_nums.push(day_num);
            }
            let in_scope = match scope {
                StatsScope::AllTime | StatsScope::History => true,
                StatsScope::Last30Days => day_num >= min_day && day_num <= today_days,
            };
            if in_scope {
                total_active_secs = total_active_secs.saturating_add(d.active_secs);
                total_squares_filled = total_squares_filled.saturating_add(d.squares_filled as u64);
                daily_completions_scoped = daily_completions_scoped.saturating_add(d.puzzles_solved);
                if is_active {
                    active_days_scoped += 1;
                }
            }
        }
        let total_completions: u32 = match scope {
            StatsScope::AllTime | StatsScope::History => scoped_records
                .iter()
                .map(|r| r.solve_count.max(1))
                .sum::<u32>()
                .max(daily_completions_scoped),
            StatsScope::Last30Days => daily_completions_scoped.max(unique_solved),
        };
        // Fallback if solve records exist with timing but daily buckets were empty (e.g. imported records)
        if total_active_secs == 0 {
            total_active_secs = scoped_records.iter().map(|r| r.best_solve_secs).sum();
        }

        // Mean solve duration strictly across completed timed puzzles in scope
        let mut solved_timed_sum = 0u64;
        let mut solved_timed_n = 0u64;
        for r in &scoped_records {
            let secs = if r.best_solve_secs > 0 {
                r.best_solve_secs
            } else {
                r.last_solve_secs
            };
            if secs > 0 {
                solved_timed_sum = solved_timed_sum.saturating_add(secs);
                solved_timed_n += 1;
            }
        }
        let solved_avg_secs = (solved_timed_n > 0).then(|| solved_timed_sum / solved_timed_n);

        // Exact current & longest active-day streaks (all-time factual streaks!)
        all_active_day_nums.sort_unstable();
        all_active_day_nums.dedup();
        let (current_streak, longest_streak) = compute_streaks(&all_active_day_nums, today_days);

        // Grid Size Band performance table
        let mut band_rows = Vec::with_capacity(SizeBand::ALL.len());
        for band in SizeBand::ALL {
            let mut solved = 0u32;
            let mut timed_sum = 0u64;
            let mut timed_n = 0u64;
            let mut best: Option<u64> = None;
            let mut cells_sum = 0u64;
            let mut pace_time_sum = 0u64;
            for r in &scoped_records {
                if SizeBand::from_dims(r.width, r.height) != band {
                    continue;
                }
                solved += 1;
                if r.best_solve_secs > 0 {
                    timed_sum += r.best_solve_secs;
                    timed_n += 1;
                    best = Some(best.map_or(r.best_solve_secs, |b| b.min(r.best_solve_secs)));
                    let area = (r.width * r.height) as u64;
                    if area > 0 {
                        cells_sum += area;
                        pace_time_sum += r.best_solve_secs;
                    }
                }
            }
            let avg_secs = (timed_n > 0).then(|| timed_sum / timed_n);
            let pace_per_100_secs = (cells_sum > 0).then(|| (pace_time_sum * 100) / cells_sum);
            band_rows.push(BandStatRow {
                band,
                solved,
                avg_secs,
                best_secs: best,
                pace_per_100_secs,
            });
        }

        // 12-week (84-day) paper activity matrix aligned Monday..Sunday
        let mon_offset = ((today.weekday as i64) + 6) % 7; // Mon=0 .. Sun=6
        let current_week_sunday = today_days + (6 - mon_offset);
        let start_day = current_week_sunday - 83;
        let mut activity_84 = Vec::with_capacity(84);
        for d in start_day..=current_week_sunday {
            let key = format_date_key(d);
            let (puzzles_solved, active_secs) = self
                .daily
                .get(&key)
                .map(|st| (st.puzzles_solved, st.active_secs))
                .unwrap_or((0, 0));
            activity_84.push(ActivityDay {
                date_key: key,
                puzzles_solved,
                active_secs,
                is_future: d > today_days,
            });
        }

        let recent_solves = scoped_records.into_iter().take(12).cloned().collect();

        StatsSummary {
            unique_solved,
            total_completions,
            total_active_secs,
            solved_avg_secs,
            pure_count,
            pure_pct,
            active_days: active_days_scoped,
            current_streak,
            longest_streak,
            total_squares_filled,
            band_rows,
            activity_84,
            recent_solves,
        }
    }
    pub fn migrate_puzzle_id(&mut self, old_id: &str, new_id: &str) -> bool {
        if old_id == new_id {
            return false;
        }
        if let Some(mut rec) = self.records.remove(old_id) {
            rec.puzzle_id = new_id.to_string();
            if let Some(existing) = self.records.get_mut(new_id) {
                existing.solve_count = existing.solve_count.saturating_add(rec.solve_count);
                existing.best_solve_secs = match (existing.best_solve_secs, rec.best_solve_secs) {
                    (0, b) => b,
                    (a, 0) => a,
                    (a, b) => a.min(b),
                };
                if rec.first_solved_at > 0
                    && (existing.first_solved_at == 0
                        || rec.first_solved_at < existing.first_solved_at)
                {
                    existing.first_solved_at = rec.first_solved_at;
                    existing.first_solve_secs = rec.first_solve_secs;
                }
                if rec.last_solved_at > existing.last_solved_at {
                    existing.last_solved_at = rec.last_solved_at;
                    existing.last_solved_date = rec.last_solved_date;
                    existing.last_solve_secs = rec.last_solve_secs;
                    existing.last_pure = rec.last_pure;
                }
                existing.pure_solve |= rec.pure_solve;
                existing.filled_squares = existing.filled_squares.max(rec.filled_squares);
                if existing.source_url.is_none() && rec.source_url.is_some() {
                    existing.source_url = rec.source_url;
                }
            } else {
                self.records.insert(new_id.to_string(), rec);
            }
            true
        } else {
            false
        }
    }
}

fn source_label_for(puzzle: &Puzzle) -> String {
    if puzzle.built_in {
        "Starter".into()
    } else if puzzle.id.starts_with("webpbn-") {
        "WebPBN".into()
    } else if puzzle.id.starts_with("hanjiestar-") {
        "Hanjie-Star".into()
    } else if puzzle.id.starts_with("nonogramdb-") || puzzle.id.starts_with("nondb-") {
        "Nonogram-DB".into()
    } else {
        "Local".into()
    }
}

fn compute_streaks(sorted_days: &[i64], today_days: i64) -> (u32, u32) {
    // Ignore future-dated entries (e.g., transient RTC jump before NTP sync) so they neither
    // break an active streak nor fabricate future streak length.
    let valid_len = sorted_days.partition_point(|&d| d <= today_days);
    let days = &sorted_days[..valid_len];
    if days.is_empty() {
        return (0, 0);
    }
    let mut longest = 1u32;
    let mut cur = 1u32;
    for w in days.windows(2) {
        if w[1] == w[0] + 1 {
            cur += 1;
            longest = longest.max(cur);
        } else {
            cur = 1;
        }
    }
    // Current streak counts if the user was active today OR yesterday (no panic nagging mid-day!).
    let last = *days.last().unwrap();
    let current = if last == today_days || last == today_days - 1 {
        let mut run = 1u32;
        for i in (1..days.len()).rev() {
            if days[i] == days[i - 1] + 1 {
                run += 1;
            } else {
                break;
            }
        }
        run
    } else {
        0
    };
    (current, longest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_date_key_rejects_impossible_calendar_dates() {
        assert!(parse_date_key("2024-02-29").is_some());
        assert_eq!(parse_date_key("2026-02-29"), None);
        assert_eq!(parse_date_key("2026-02-31"), None);
        assert_eq!(parse_date_key("2026-04-31"), None);
        assert_eq!(parse_date_key("2026-01-01-extra"), None);
    }

    #[test]
    fn migrate_puzzle_id_preserves_last_pure_and_earliest_first_solve() {
        let mut ledger = StatsLedger::default();
        ledger.records.insert(
            "old-id".into(),
            SolveRecord {
                puzzle_id: "old-id".into(),
                title: "Puzzle".into(),
                width: 10,
                height: 10,
                first_solved_at: 100,
                last_solved_at: 500,
                last_solved_date: "2026-12-20".into(),
                first_solve_secs: 95,
                best_solve_secs: 80,
                last_solve_secs: 80,
                solve_count: 2,
                pure_solve: true,
                last_pure: false,
                filled_squares: 40,
                ..Default::default()
            },
        );
        ledger.records.insert(
            "new-id".into(),
            SolveRecord {
                puzzle_id: "new-id".into(),
                title: "Puzzle".into(),
                width: 10,
                height: 10,
                first_solved_at: 200,
                last_solved_at: 300,
                last_solved_date: "2026-12-19".into(),
                first_solve_secs: 110,
                best_solve_secs: 110,
                last_solve_secs: 110,
                solve_count: 1,
                pure_solve: true,
                last_pure: true,
                filled_squares: 35,
                ..Default::default()
            },
        );

        assert!(ledger.migrate_puzzle_id("old-id", "new-id"));
        let merged = ledger.records.get("new-id").unwrap();
        assert_eq!(merged.first_solved_at, 100);
        assert_eq!(merged.first_solve_secs, 95);
        assert_eq!(merged.last_solved_at, 500);
        assert!(!merged.last_pure);
        assert!(merged.pure_solve);
        assert_eq!(merged.solve_count, 3);
        assert_eq!(merged.best_solve_secs, 80);
    }
}
