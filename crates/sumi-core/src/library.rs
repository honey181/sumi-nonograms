use crate::history::PuzzleDoc;
use crate::online::{DifficultyFilter, QualityFilter, SizeFilter};
use crate::puzzle::Puzzle;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

/// Default folder name for the built-in starter puzzles.
pub const STARTER_FOLDER_NAME: &str = "Starter Folio";

/// A top-level item rendered on the Library shelf: either a folder card or an individual puzzle card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryItem {
    Folder(String),
    Puzzle(usize),
}

/// Local library status filter (matching e-book shelf filters).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LocalStatusFilter {
    All,
    InProgress,
    Unsolved,
    Solved,
    Pinned,
}

impl LocalStatusFilter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::InProgress,
        Self::Unsolved,
        Self::Solved,
        Self::Pinned,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::InProgress => "In Progress",
            Self::Unsolved => "Unsolved",
            Self::Solved => "Solved",
            Self::Pinned => "Pinned",
        }
    }
}

/// Full local sorting options matching & exceeding WebPBN.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LocalSortOrder {
    AddedAsc,
    Newest,
    TopRated,
    Easiest,
    Hardest,
    Smallest,
    Largest,
    Title,
}

impl LocalSortOrder {
    pub const ALL: [Self; 8] = [
        Self::AddedAsc,
        Self::Newest,
        Self::TopRated,
        Self::Easiest,
        Self::Hardest,
        Self::Smallest,
        Self::Largest,
        Self::Title,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::AddedAsc => "Default",
            Self::Newest => "Newest",
            Self::TopRated => "Top Rated",
            Self::Easiest => "Easiest",
            Self::Hardest => "Hardest",
            Self::Smallest => "Smallest",
            Self::Largest => "Largest",
            Self::Title => "Title",
        }
    }
}

/// Selected shelf/folder filter in the local library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderFilter {
    All,
    Unsorted,
    Named(String),
}

impl FolderFilter {
    pub fn label(&self) -> &str {
        match self {
            Self::All => "All Folders",
            Self::Unsorted => "Unsorted",
            Self::Named(n) => n.as_str(),
        }
    }
}

/// Full local library query (mirrors WebPBN's filters + folders + status).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalQuery {
    pub search_text: String,
    pub status: LocalStatusFilter,
    pub size: SizeFilter,
    pub min_quality: QualityFilter,
    pub difficulty: DifficultyFilter,
    pub sort: LocalSortOrder,
    pub folder: FolderFilter,
}

impl Default for LocalQuery {
    fn default() -> Self {
        Self {
            search_text: String::new(),
            status: LocalStatusFilter::All,
            size: SizeFilter::Any,
            min_quality: QualityFilter::Any,
            difficulty: DifficultyFilter::Any,
            sort: LocalSortOrder::AddedAsc,
            folder: FolderFilter::All,
        }
    }
}

impl LocalQuery {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// True when viewing the unfiltered Library root (shows Folder Cards + unfiled root puzzles).
    pub fn is_root_browse(&self) -> bool {
        self.folder == FolderFilter::All
            && self.status == LocalStatusFilter::All
            && self.size == SizeFilter::Any
            && self.min_quality == QualityFilter::Any
            && self.difficulty == DifficultyFilter::Any
            && self.search_text.trim().is_empty()
    }

    /// True when any search or filter constraint (aside from folder/sort) is active.
    pub fn has_non_folder_filters(&self) -> bool {
        self.status != LocalStatusFilter::All
            || self.size != SizeFilter::Any
            || self.min_quality != QualityFilter::Any
            || self.difficulty != DifficultyFilter::Any
            || !self.search_text.trim().is_empty()
    }

    pub fn summary_line(&self) -> String {
        let mut parts = Vec::new();
        if self.folder != FolderFilter::All {
            parts.push(format!("Folder: {}", self.folder.label()));
        }
        if self.status != LocalStatusFilter::All {
            parts.push(self.status.label().to_string());
        }
        if self.size != SizeFilter::Any {
            parts.push(format!("Size {}", self.size.label()));
        }
        if self.min_quality != QualityFilter::Any {
            parts.push(format!("Qual {}", self.min_quality.label()));
        }
        if self.difficulty != DifficultyFilter::Any {
            parts.push(self.difficulty.label().to_string());
        }
        if !self.search_text.trim().is_empty() {
            parts.push(format!("\"{}\"", self.search_text.trim()));
        }
        parts.push(format!("Sort: {}", self.sort.label()));
        parts.join("  |  ")
    }
}

/// Persistent library metadata:
/// - `solved_ids`: permanent record of every puzzle ID ever completed (survives removing puzzles
///   from the library so Browse WebPBN ALWAYS knows what you already solved!).
/// - `removed_builtin_ids`: tracks built-in starter puzzles the user chose to hide/remove.
/// - `folders` & `puzzle_folders`: user-created shelves/collections (synced cleanly with subfolders).
/// - `pinned_ids`: starred/pinned favorites.
/// - `last_opened_id`: used for optional auto-resume on app startup.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryMeta {
    pub solved_ids: HashSet<String>,
    pub removed_builtin_ids: HashSet<String>,
    pub pinned_ids: HashSet<String>,
    pub pinned_folders: HashSet<String>,
    pub folders: Vec<String>,
    pub puzzle_folders: HashMap<String, String>,
    pub last_opened_id: Option<String>,
    pub starter_folder_initialized: bool,
}

impl LibraryMeta {
    pub fn load_or_default(path: &Path) -> Self {
        crate::load_json_with_backup::<Self>(path)
            .map(|(m, _)| m)
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = crate::write_atomic_with_backup(path, json.as_bytes(), true);
        }
    }

    pub fn is_solved(&self, puzzle_id: &str) -> bool {
        self.solved_ids.contains(puzzle_id)
    }

    pub fn mark_solved(&mut self, puzzle_id: &str) {
        self.solved_ids.insert(puzzle_id.to_string());
    }

    pub fn is_pinned(&self, puzzle_id: &str) -> bool {
        self.pinned_ids.contains(puzzle_id)
    }

    pub fn is_folder_pinned(&self, folder_name: &str) -> bool {
        self.pinned_folders.contains(folder_name)
    }

    pub fn toggle_folder_pin(&mut self, folder_name: &str) -> bool {
        if self.pinned_folders.contains(folder_name) {
            self.pinned_folders.remove(folder_name);
            false
        } else {
            self.pinned_folders.insert(folder_name.to_string());
            true
        }
    }

    /// One-time initialization: places the built-in starter folio puzzles into their own
    /// `"Starter Folio"` folder so the Library root starts clean and organized.
    /// Respects any later user rename/move/deletion (never re-creates after initialization).
    pub fn ensure_starter_folder(&mut self, puzzles: &[Puzzle]) -> bool {
        if self.starter_folder_initialized {
            return false;
        }
        self.starter_folder_initialized = true;
        let has_unfiled_builtin = puzzles
            .iter()
            .any(|p| p.built_in && self.folder_of(p).is_none());
        if has_unfiled_builtin {
            if !self
                .folders
                .iter()
                .any(|f| f.eq_ignore_ascii_case(STARTER_FOLDER_NAME))
            {
                self.folders.push(STARTER_FOLDER_NAME.to_string());
                self.folders.sort_by_key(|f| f.to_ascii_lowercase());
            }
            for p in puzzles {
                if p.built_in && self.folder_of(p).is_none() {
                    self.puzzle_folders
                        .insert(p.id.clone(), STARTER_FOLDER_NAME.to_string());
                }
            }
        }
        true
    }

    pub fn toggle_pin(&mut self, puzzle_id: &str) -> bool {
        if self.pinned_ids.contains(puzzle_id) {
            self.pinned_ids.remove(puzzle_id);
            false
        } else {
            self.pinned_ids.insert(puzzle_id.to_string());
            true
        }
    }

    pub fn create_folder(&mut self, raw_name: &str, data_dir: &Path) -> Option<String> {
        let clean = sanitize_folder_name(raw_name);
        if clean.is_empty() {
            return None;
        }
        if !self.folders.iter().any(|f| f.eq_ignore_ascii_case(&clean)) {
            self.folders.push(clean.clone());
            self.folders.sort_by_key(|f| f.to_ascii_lowercase());
            let _ = fs::create_dir_all(data_dir.join("library").join(&clean));
            Some(clean)
        } else {
            None
        }
    }

    fn migrate_puzzle_id(&mut self, data_dir: &Path, old_id: &str, new_id: &str) {
        if old_id == new_id {
            return;
        }
        if self.pinned_ids.remove(old_id) {
            self.pinned_ids.insert(new_id.to_string());
        }
        if self.solved_ids.remove(old_id) {
            self.solved_ids.insert(new_id.to_string());
        }
        if let Some(folder) = self.puzzle_folders.remove(old_id) {
            self.puzzle_folders.entry(new_id.to_string()).or_insert(folder);
        }
        if self.last_opened_id.as_deref() == Some(old_id) {
            self.last_opened_id = Some(new_id.to_string());
        }
        let sheets_dir = data_dir.join("sheets");
        let old_sheet = sheets_dir.join(format!("{}.json", old_id));
        let new_sheet = sheets_dir.join(format!("{}.json", new_id));
        if old_sheet.exists() && !new_sheet.exists() {
            let _ = fs::rename(&old_sheet, &new_sheet);
        }
        let old_bak = crate::backup_path(&old_sheet);
        let new_bak = crate::backup_path(&new_sheet);
        if old_bak.exists() && !new_bak.exists() {
            let _ = fs::rename(&old_bak, &new_bak);
        }
    }

    pub fn rename_folder(&mut self, old_name: &str, new_raw: &str, data_dir: &Path) -> Option<String> {
        self.rename_folder_with_migrations(old_name, new_raw, data_dir)
            .map(|(clean, _)| clean)
    }

    pub fn rename_folder_with_migrations(
        &mut self,
        old_name: &str,
        new_raw: &str,
        data_dir: &Path,
    ) -> Option<(String, Vec<(String, String)>)> {
        let clean = sanitize_folder_name(new_raw);
        if clean.is_empty() || clean.eq_ignore_ascii_case(old_name) {
            return None;
        }
        if self.folders.iter().any(|f| f.eq_ignore_ascii_case(&clean)) {
            return None;
        }
        {
            let slot = self.folders.iter_mut().find(|f| f.as_str() == old_name)?;
            *slot = clean.clone();
            self.folders.sort_by_key(|f| f.to_ascii_lowercase());
        }
        if self.pinned_folders.remove(old_name) {
            self.pinned_folders.insert(clean.clone());
        }
        for folder in self.puzzle_folders.values_mut() {
            if folder == old_name {
                *folder = clean.clone();
            }
        }
        let old_dir = data_dir.join("library").join(old_name);
        let new_dir = data_dir.join("library").join(&clean);
        let mut migrations = Vec::new();
        if old_dir.exists() && !new_dir.exists() && fs::rename(&old_dir, &new_dir).is_ok() {
            if let Ok(entries) = fs::read_dir(&new_dir) {
                for ent in entries.flatten() {
                    let p = ent.path();
                    if p.file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|n| n.starts_with('.'))
                    {
                        continue;
                    }
                    if p.is_file()
                        && p.extension()
                            .and_then(|s| s.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("non"))
                    {
                        if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                            let old_id = crate::online::local_non_puzzle_id(stem, Some(old_name));
                            let new_id = crate::online::local_non_puzzle_id(stem, Some(&clean));
                            self.migrate_puzzle_id(data_dir, &old_id, &new_id);
                            migrations.push((old_id, new_id));
                        }
                    }
                }
            }
        }
        Some((clean, migrations))
    }

    /// Deletes a folder safely: all puzzles inside return to Unsorted (never deleted!).
    pub fn delete_folder(&mut self, name: &str, data_dir: &Path) {
        let _ = self.delete_folder_with_migrations(name, data_dir);
    }

    /// Deletes a folder safely, moving any physical files up to `data/library/` without
    /// overwriting colliding filenames, and returns `(old_id, new_id)` pairs for migrated `.non` files.
    pub fn delete_folder_with_migrations(
        &mut self,
        name: &str,
        data_dir: &Path,
    ) -> Vec<(String, String)> {
        self.folders.retain(|f| f != name);
        self.pinned_folders.remove(name);
        self.puzzle_folders.retain(|_, v| v != name);
        let mut migrations = Vec::new();
        // Move any physical files out of that subfolder up to `data/library/` so nothing is lost.
        let lib_dir = data_dir.join("library");
        let sub = lib_dir.join(name);
        let folder_tag: String = sanitize_folder_name(name)
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        if let Ok(entries) = fs::read_dir(&sub) {
            for ent in entries.flatten() {
                let p = ent.path();
                if p.is_file() {
                    let Some(fname) = p.file_name() else {
                        continue;
                    };
                    if fname.to_str().is_some_and(|n| n.starts_with('.')) {
                        let _ = fs::remove_file(&p);
                        continue;
                    }
                    let old_stem = p
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .map(|s| s.to_string());
                    let ext_str = p
                        .extension()
                        .and_then(|s| s.to_str())
                        .map(|s| s.to_string());
                    let is_non = ext_str
                        .as_deref()
                        .is_some_and(|e| e.eq_ignore_ascii_case("non"));

                    let mut dst = lib_dir.join(fname);
                    if dst.exists() {
                        let base_stem = old_stem.as_deref().unwrap_or("puzzle");
                        let tag = if folder_tag.is_empty() { "moved" } else { folder_tag.as_str() };
                        let mut attempt = 0usize;
                        loop {
                            let cand_stem = if attempt == 0 {
                                format!("{}_{}", base_stem, tag)
                            } else {
                                format!("{}_{}_{}", base_stem, tag, attempt + 1)
                            };
                            let cand_name = match ext_str.as_deref() {
                                Some(e) if !e.is_empty() => format!("{}.{}", cand_stem, e),
                                _ => cand_stem,
                            };
                            let cand = lib_dir.join(cand_name);
                            if !cand.exists() {
                                dst = cand;
                                break;
                            }
                            attempt += 1;
                        }
                    }
                    if fs::rename(&p, &dst).is_ok() && is_non {
                        if let (Some(old_s), Some(new_s)) = (
                            old_stem.as_deref(),
                            dst.file_stem().and_then(|s| s.to_str()),
                        ) {
                            let old_id = crate::online::local_non_puzzle_id(old_s, Some(name));
                            let new_id = crate::online::local_non_puzzle_id(new_s, None);
                            self.migrate_puzzle_id(data_dir, &old_id, &new_id);
                            migrations.push((old_id, new_id));
                        }
                    }
                }
            }
        }
        let _ = fs::remove_dir(&sub);
        migrations
    }

    pub fn folder_of<'a>(&'a self, puzzle: &'a Puzzle) -> Option<&'a str> {
        match self.puzzle_folders.get(&puzzle.id) {
            Some(s) if s.is_empty() => None,
            Some(s) => Some(s.as_str()),
            None => puzzle.disk_folder.as_deref(),
        }
    }

    pub fn assign_folder(&mut self, puzzle_id: &str, folder: Option<&str>) {
        match folder {
            Some(name) => {
                let canonical = if let Some(existing) =
                    self.folders.iter().find(|f| f.eq_ignore_ascii_case(name))
                {
                    existing.clone()
                } else {
                    self.folders.push(name.to_string());
                    self.folders.sort_by_key(|f| f.to_ascii_lowercase());
                    name.to_string()
                };
                self.puzzle_folders.insert(puzzle_id.to_string(), canonical);
            }
            None => {
                self.puzzle_folders.remove(puzzle_id);
            }
        }
    }

    /// Assigns a puzzle to a folder or explicitly unfiles it to `Unsorted`
    /// (preserving the override even if the `.non` file lives inside a USB subfolder).
    pub fn assign_folder_for(&mut self, puzzle: &Puzzle, folder: Option<&str>) {
        match folder {
            Some(name) => self.assign_folder(&puzzle.id, Some(name)),
            None => {
                if puzzle.disk_folder.is_some() {
                    self.puzzle_folders
                        .insert(puzzle.id.clone(), String::new());
                } else {
                    self.puzzle_folders.remove(&puzzle.id);
                }
            }
        }
    }

    /// Registers any user-created USB subfolders discovered inside `data/library/`.
    pub fn sync_disk_folders(&mut self, data_dir: &Path) {
        let lib_dir = data_dir.join("library");
        let Ok(entries) = fs::read_dir(&lib_dir) else {
            return;
        };
        for ent in entries.flatten() {
            let path = ent.path();
            if path.is_dir() {
                if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                    if name.starts_with('.') {
                        continue;
                    }
                    let clean = name.trim();
                    if !clean.is_empty()
                        && !self.folders.iter().any(|f| f.eq_ignore_ascii_case(clean))
                    {
                        self.folders.push(clean.to_string());
                    }
                }
            }
        }
        self.folders.sort_by_key(|f| f.to_ascii_lowercase());
    }

    /// Wipes stored solved history and deletes orphaned sheet files (including `.bak` backups)
    /// for puzzles no longer in the active library (explicitly triggered from Settings -> Grid).
    /// Removed Starter puzzles stay removed unless explicitly restored via `Restore Starter(s)`.
    pub fn clear_solved_history_and_orphans(
        &mut self,
        data_dir: &Path,
        active_ids: &HashSet<String>,
    ) -> usize {
        self.solved_ids.clear();
        let mut removed_sheets = 0usize;
        let sheets_dir = data_dir.join("sheets");
        if let Ok(entries) = fs::read_dir(&sheets_dir) {
            for ent in entries.flatten() {
                let path = ent.path();
                if path.is_file() {
                    let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
                    let stem = fname
                        .strip_suffix(".json.bak")
                        .or_else(|| fname.strip_suffix(".json"))
                        .unwrap_or_else(|| {
                            path.file_stem().and_then(|s| s.to_str()).unwrap_or("")
                        });
                    if !active_ids.contains(stem) && fs::remove_file(&path).is_ok() {
                        removed_sheets += 1;
                    }
                }
            }
        }
        removed_sheets
    }
}

pub fn sanitize_folder_name(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .take(28)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Applies the full WebPBN-grade local filter & sort pipeline to the library.
pub fn filter_and_sort_library(
    puzzles: &[Puzzle],
    docs: &[PuzzleDoc],
    meta: &LibraryMeta,
    query: &LocalQuery,
) -> Vec<usize> {
    let needle = query.search_text.trim().to_ascii_lowercase();
    let (min_area, max_area) = match query.size {
        SizeFilter::Any => (0, usize::MAX),
        SizeFilter::Small => (1, 100),
        SizeFilter::Medium => (100, 225),
        SizeFilter::Classic => (225, 400),
        SizeFilter::Large => (400, 625),
        SizeFilter::XL => (625, usize::MAX),
    };
    let min_qual = match query.min_quality {
        QualityFilter::Any => 0.0f32,
        QualityFilter::Q35 => 3.5,
        QualityFilter::Q40 => 4.0,
        QualityFilter::Q425 => 4.25,
        QualityFilter::Q45 => 4.5,
    };

    let mut indices: Vec<usize> = (0..puzzles.len())
        .filter(|&i| {
            let p = &puzzles[i];
            let d = &docs[i];

            // 1. Folder filter
            match &query.folder {
                FolderFilter::All => {}
                FolderFilter::Unsorted => {
                    if meta.folder_of(p).is_some() {
                        return false;
                    }
                }
                FolderFilter::Named(target) => {
                    if meta.folder_of(p) != Some(target.as_str()) {
                        return false;
                    }
                }
            }

            // 2. Status filter
            match query.status {
                LocalStatusFilter::All => {}
                LocalStatusFilter::InProgress => {
                    if d.solved || !d.has_any_progress() {
                        return false;
                    }
                }
                LocalStatusFilter::Unsolved => {
                    if d.solved {
                        return false;
                    }
                }
                LocalStatusFilter::Solved => {
                    if !d.solved {
                        return false;
                    }
                }
                LocalStatusFilter::Pinned => {
                    if !meta.is_pinned(&p.id) {
                        return false;
                    }
                }
            }

            // 3. Size filter
            let area = p.width * p.height;
            if area < min_area || area > max_area {
                return false;
            }

            // 4. Min Quality filter
            if min_qual > 0.0 {
                let q = p.quality_rating.unwrap_or(0.0);
                if q < min_qual {
                    return false;
                }
            }

            // 5. Difficulty filter
            let diff_score = p.diff_rating.unwrap_or(p.difficulty as f32);
            match query.difficulty {
                DifficultyFilter::Any => {}
                DifficultyFilter::Easy => {
                    if diff_score > 2.25 {
                        return false;
                    }
                }
                DifficultyFilter::Medium => {
                    if diff_score <= 2.25 || diff_score > 3.5 {
                        return false;
                    }
                }
                DifficultyFilter::Hard => {
                    if diff_score <= 3.5 {
                        return false;
                    }
                }
            }

            // 6. Search text (matches title if solved or searched explicitly, author, ID, number)
            if !needle.is_empty() {
                let num_s = format!("#{}", p.number);
                let hay_id = p.id.to_ascii_lowercase();
                let hay_author = p.author.to_ascii_lowercase();
                let hay_title = p.title.to_ascii_lowercase();
                if !hay_title.contains(&needle)
                    && !hay_author.contains(&needle)
                    && !hay_id.contains(&needle)
                    && !num_s.contains(&needle)
                {
                    return false;
                }
            }

            true
        })
        .collect();

    // Sort results (pinned items gently bubble to top ONLY in Default order so explicit sorts stay exact!).
    indices.sort_by(|&a, &b| {
        let pa = &puzzles[a];
        let pb = &puzzles[b];
        match query.sort {
            LocalSortOrder::AddedAsc => {
                let pin_cmp = meta.is_pinned(&pb.id).cmp(&meta.is_pinned(&pa.id));
                pin_cmp.then_with(|| pa.number.cmp(&pb.number))
            }
            LocalSortOrder::Newest => pb
                .added_at
                .cmp(&pa.added_at)
                .then_with(|| pb.number.cmp(&pa.number)),
            LocalSortOrder::TopRated => {
                let qa = pa.quality_rating.unwrap_or(0.0);
                let qb = pb.quality_rating.unwrap_or(0.0);
                qb.total_cmp(&qa).then_with(|| pa.number.cmp(&pb.number))
            }
            LocalSortOrder::Easiest => {
                let da = pa.diff_rating.unwrap_or(pa.difficulty as f32);
                let db = pb.diff_rating.unwrap_or(pb.difficulty as f32);
                da.total_cmp(&db).then_with(|| pa.number.cmp(&pb.number))
            }
            LocalSortOrder::Hardest => {
                let da = pa.diff_rating.unwrap_or(pa.difficulty as f32);
                let db = pb.diff_rating.unwrap_or(pb.difficulty as f32);
                db.total_cmp(&da).then_with(|| pa.number.cmp(&pb.number))
            }
            LocalSortOrder::Smallest => (pa.width * pa.height)
                .cmp(&(pb.width * pb.height))
                .then_with(|| pa.number.cmp(&pb.number)),
            LocalSortOrder::Largest => (pb.width * pb.height)
                .cmp(&(pa.width * pa.height))
                .then_with(|| pa.number.cmp(&pb.number)),
            LocalSortOrder::Title => pa
                .title
                .to_ascii_lowercase()
                .cmp(&pb.title.to_ascii_lowercase()),
        }
    });

    indices
}

/// Builds the visible Library shelf items:
/// - At the unfiltered root (`FolderFilter::All` with no active search/filter), displays
///   **Folder Cards** first (cleaning up the Home view!) followed by any unfiled root puzzles.
/// - Inside a folder, in `Unsorted`, or whenever a search/filter is active, displays matching puzzles.
pub fn build_library_items(
    puzzles: &[Puzzle],
    docs: &[PuzzleDoc],
    meta: &LibraryMeta,
    query: &LocalQuery,
) -> Vec<LibraryItem> {
    if query.is_root_browse() {
        let mut items = Vec::with_capacity(meta.folders.len() + puzzles.len());

        // 1. Folders first (pinned folders bubble to top, then alphabetical / Starter Folio cleanly)
        let mut folders = meta.folders.clone();
        folders.sort_by(|a, b| {
            meta.is_folder_pinned(b)
                .cmp(&meta.is_folder_pinned(a))
                .then_with(|| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()))
        });
        for name in folders {
            items.push(LibraryItem::Folder(name));
        }

        // 2. Unfiled (root-level) puzzles only — puzzles inside folders stay tucked in their folders!
        let mut root_q = query.clone();
        root_q.folder = FolderFilter::Unsorted;
        for idx in filter_and_sort_library(puzzles, docs, meta, &root_q) {
            items.push(LibraryItem::Puzzle(idx));
        }
        items
    } else {
        filter_and_sort_library(puzzles, docs, meta, query)
            .into_iter()
            .map(LibraryItem::Puzzle)
            .collect()
    }
}

/// Returns `(total_puzzles, solved_puzzles, in_progress_puzzles, preview_indices)` for a named folder.
pub fn folder_summary(
    folder_name: &str,
    puzzles: &[Puzzle],
    docs: &[PuzzleDoc],
    meta: &LibraryMeta,
) -> (usize, usize, usize, Vec<usize>) {
    let mut total = 0usize;
    let mut solved = 0usize;
    let mut in_prog = 0usize;
    let mut solved_idxs = Vec::new();
    let mut other_idxs = Vec::new();
    for (i, p) in puzzles.iter().enumerate() {
        if meta.folder_of(p) == Some(folder_name) {
            total += 1;
            if docs[i].solved {
                solved += 1;
                solved_idxs.push(i);
            } else {
                if docs[i].has_any_progress() {
                    in_prog += 1;
                }
                other_idxs.push(i);
            }
        }
    }
    let mut previews = Vec::with_capacity(4);
    for i in solved_idxs.into_iter().chain(other_idxs) {
        if previews.len() < 4 {
            previews.push(i);
        }
    }
    (total, solved, in_prog, previews)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assign_folder_reuses_existing_case_variant() {
        let mut meta = LibraryMeta::default();
        meta.folders.push("Evening Chill".into());
        meta.assign_folder("p-1", Some("evening chill"));
        assert_eq!(meta.folders, vec!["Evening Chill".to_string()]);
        assert_eq!(
            meta.puzzle_folders.get("p-1").map(String::as_str),
            Some("Evening Chill")
        );
    }
}
