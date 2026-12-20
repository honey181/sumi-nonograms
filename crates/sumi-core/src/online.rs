use crate::puzzle::{solve_line_logic, Puzzle};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const USER_AGENT: &str = "SumiNonograms/0.1 (Kobo E-Ink Client)";

/// Online nonogram archives (WebPBN, Hanjie-Star, Nonogram-DB).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OnlineSource {
    /// WebPBN (webpbn.com): user-created puzzles, pbnsolve verified, quality/diff ratings, XML API.
    WebPbn,
    /// #2 — Hanjie-Star (hanjie-star.com): ~50k active monochrome puzzles, topic tags, hearts, solve stats, clean clues.
    HanjieStar,
    /// #3 — Nonogram-DB (github.com/Sprunth/nonogram-db): open-licensed .non collections + any direct .non URL.
    NonogramDb,
}

impl OnlineSource {
    /// Ordered strictly by overall puzzle quality, verification, and catalog depth.
    pub const ALL: [Self; 3] = [Self::WebPbn, Self::HanjieStar, Self::NonogramDb];

    pub fn tab_label(self) -> &'static str {
        match self {
            Self::WebPbn => "1. WebPBN",
            Self::HanjieStar => "2. Hanjie-Star",
            Self::NonogramDb => "3. Nonogram-DB",
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            Self::WebPbn => "WebPBN",
            Self::HanjieStar => "Hanjie-Star",
            Self::NonogramDb => "Nonogram-DB",
        }
    }

    pub fn host_label(self) -> &'static str {
        match self {
            Self::WebPbn => "webpbn.com",
            Self::HanjieStar => "hanjie-star.com",
            Self::NonogramDb => "Sprunth/nonogram-db",
        }
    }

    pub fn search_placeholder(self, keyboard_open: bool) -> &'static str {
        match (self, keyboard_open) {
            (Self::WebPbn, true) => "Type title, @author, #ID, or webpbn.com URL |",
            (Self::WebPbn, false) => "Search title, @author, #ID, or enter a puzzle/.non URL...",
            (Self::HanjieStar, true) => "Type title, @author, or hanjie-star.com URL |",
            (Self::HanjieStar, false) => "Search title, @author, or enter a hanjie-star.com / .non URL...",
            (Self::NonogramDb, true) => "Filter collection name or enter any https://.../*.non URL |",
            (Self::NonogramDb, false) => "Filter open .non archive or enter any https://.../*.non URL...",
        }
    }
}

/// Size filter mapped to WebPBN's `minsize` / `maxsize` (total cells) and Hanjie-Star's `colsmin`/`rowsmin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SizeFilter {
    Any,
    Small,   // 5x5 .. 10x10 (25..100)
    Medium,  // 10x10 .. 15x15 (100..225)
    Classic, // 15x15 .. 20x20 (225..400)
    Large,   // 20x20 .. 25x25 (400..625)
    XL,      // 25x25 .. 35x35 (625..1225)
}

impl SizeFilter {
    pub const ALL: [Self; 6] = [
        Self::Any,
        Self::Small,
        Self::Medium,
        Self::Classic,
        Self::Large,
        Self::XL,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "Any",
            Self::Small => "5-10",
            Self::Medium => "10-15",
            Self::Classic => "15-20",
            Self::Large => "20-25",
            Self::XL => "25-35",
        }
    }

    fn bounds(self) -> (u32, u32) {
        match self {
            Self::Any => (25, 1225),
            Self::Small => (25, 100),
            Self::Medium => (100, 225),
            Self::Classic => (225, 400),
            Self::Large => (400, 625),
            Self::XL => (625, 1225),
        }
    }

    fn dim_bounds(self) -> Option<(u32, u32)> {
        match self {
            Self::Any => None,
            Self::Small => Some((5, 10)),
            Self::Medium => Some((10, 15)),
            Self::Classic => Some((15, 20)),
            Self::Large => Some((20, 25)),
            Self::XL => Some((25, 35)),
        }
    }
}

/// Minimum community quality rating on WebPBN (1..5 scale, stored in quarters 4..20).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum QualityFilter {
    Any,
    Q35,
    Q40,
    Q425,
    Q45,
}

impl QualityFilter {
    pub const ALL: [Self; 5] = [Self::Any, Self::Q35, Self::Q40, Self::Q425, Self::Q45];

    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "Any",
            Self::Q35 => "3.5+",
            Self::Q40 => "4.0+",
            Self::Q425 => "4.25+",
            Self::Q45 => "4.5+",
        }
    }

    fn min_quarters(self) -> u32 {
        match self {
            Self::Any => 0,
            Self::Q35 => 14,
            Self::Q40 => 16,
            Self::Q425 => 17,
            Self::Q45 => 18,
        }
    }
}

/// Community difficulty band on WebPBN (stored in quarters 4..20).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DifficultyFilter {
    Any,
    Easy,   // 1.0 .. 2.25
    Medium, // 2.25 .. 3.5
    Hard,   // 3.5 .. 5.0
}

impl DifficultyFilter {
    pub const ALL: [Self; 4] = [Self::Any, Self::Easy, Self::Medium, Self::Hard];

    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "Any",
            Self::Easy => "Easy",
            Self::Medium => "Medium",
            Self::Hard => "Hard",
        }
    }

    fn bounds(self) -> (u32, u32) {
        match self {
            Self::Any => (0, 20),
            Self::Easy => (4, 9),
            Self::Medium => (9, 14),
            Self::Hard => (14, 20),
        }
    }
}

/// WebPBN native sort orders (`order=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortOrder {
    TopRated,
    Newest,
    Easiest,
    Hardest,
    Smallest,
    MostDiscussed,
}

impl SortOrder {
    pub const ALL: [Self; 6] = [
        Self::TopRated,
        Self::Newest,
        Self::Easiest,
        Self::Hardest,
        Self::Smallest,
        Self::MostDiscussed,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::TopRated => "Top Rated",
            Self::Newest => "Newest",
            Self::Easiest => "Easiest",
            Self::Hardest => "Hardest",
            Self::Smallest => "Smallest",
            Self::MostDiscussed => "Popular",
        }
    }

    fn code(self) -> u32 {
        match self {
            Self::TopRated => 5,
            Self::Newest => 10,
            Self::Easiest => 8,
            Self::Hardest => 7,
            Self::Smallest => 11,
            Self::MostDiscussed => 15,
        }
    }
}

/// Topic tags supported natively by `hanjie-star.com` (`tag=<24-hex-id>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HanjieTag {
    Any,
    Animal,
    Art,
    Building,
    Cartoon,
    Character,
    Fantasy,
    Food,
    Game,
    Landscape,
    Music,
    Nature,
    Object,
    Vehicle,
}

impl HanjieTag {
    pub const ROW_1: [Self; 7] = [
        Self::Any,
        Self::Animal,
        Self::Art,
        Self::Building,
        Self::Cartoon,
        Self::Character,
        Self::Fantasy,
    ];
    pub const ROW_2: [Self; 7] = [
        Self::Food,
        Self::Game,
        Self::Landscape,
        Self::Music,
        Self::Nature,
        Self::Object,
        Self::Vehicle,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "Any",
            Self::Animal => "Animal",
            Self::Art => "Art",
            Self::Building => "Building",
            Self::Cartoon => "Cartoon",
            Self::Character => "Character",
            Self::Fantasy => "Fantasy",
            Self::Food => "Food",
            Self::Game => "Game",
            Self::Landscape => "Landscape",
            Self::Music => "Music",
            Self::Nature => "Nature",
            Self::Object => "Object",
            Self::Vehicle => "Vehicle",
        }
    }

    pub fn tag_id(self) -> Option<&'static str> {
        match self {
            Self::Any => None,
            Self::Animal => Some("5c119c243ccc548c211dd2c7"),
            Self::Art => Some("5c119d763ccc548c211dd3ab"),
            Self::Building => Some("5c119d763ccc548c211dd3b5"),
            Self::Cartoon => Some("5c119d763ccc548c211dd3b7"),
            Self::Character => Some("5c119c3f3ccc548c211dd2e1"),
            Self::Fantasy => Some("5c119c913ccc548c211dd333"),
            Self::Food => Some("5c119d763ccc548c211dd3b3"),
            Self::Game => Some("5c119d763ccc548c211dd3b4"),
            Self::Landscape => Some("5c119d763ccc548c211dd3ba"),
            Self::Music => Some("5c119d763ccc548c211dd3ae"),
            Self::Nature => Some("5c119d763ccc548c211dd3aa"),
            Self::Object => Some("5c119d763ccc548c211dd3bb"),
            Self::Vehicle => Some("5c119d763ccc548c211dd3c1"),
        }
    }
}

/// Full native sort orders on `hanjie-star.com`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HanjieSort {
    TopRated,
    MostSolved,
    Newest,
    Oldest,
    Smallest,
    Largest,
    Title,
}

impl HanjieSort {
    pub const ALL: [Self; 7] = [
        Self::TopRated,
        Self::MostSolved,
        Self::Newest,
        Self::Oldest,
        Self::Smallest,
        Self::Largest,
        Self::Title,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::TopRated => "Top Rated",
            Self::MostSolved => "Solved",
            Self::Newest => "Newest",
            Self::Oldest => "Oldest",
            Self::Smallest => "Smallest",
            Self::Largest => "Largest",
            Self::Title => "A-Z",
        }
    }

    fn query_params(self) -> (&'static str, bool) {
        match self {
            Self::TopRated => ("rate", true),
            Self::MostSolved => ("solved", true),
            Self::Newest => ("date", true),
            Self::Oldest => ("date", false),
            Self::Smallest => ("size", false),
            Self::Largest => ("size", true),
            Self::Title => ("title", false),
        }
    }
}

/// Sub-collections inside `Sprunth/nonogram-db`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NonDbCollection {
    All,
    QNonograms,
    GNonograms,
    WebPbnOpen,
}

impl NonDbCollection {
    pub const ALL: [Self; 4] = [
        Self::All,
        Self::QNonograms,
        Self::GNonograms,
        Self::WebPbnOpen,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::QNonograms => "QNonograms",
            Self::GNonograms => "GNonograms",
            Self::WebPbnOpen => "WebPBN CC",
        }
    }
}

/// Sort orders for `Nonogram-DB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NonDbSort {
    NameAsc,
    NameDesc,
    Collection,
}

impl NonDbSort {
    pub const ALL: [Self; 3] = [Self::NameAsc, Self::NameDesc, Self::Collection];

    pub fn label(self) -> &'static str {
        match self {
            Self::NameAsc => "A-Z",
            Self::NameDesc => "Z-A",
            Self::Collection => "Collection",
        }
    }
}

/// Detected direct puzzle import target pasted or typed into the search bar from any tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectImport {
    WebPbn(u32),
    HanjieStar { id_hex: String, url: String },
    NonUrl(String),
}

impl DirectImport {
    pub fn canonical_id(&self) -> String {
        match self {
            Self::WebPbn(id) => format!("webpbn-{}", id),
            Self::HanjieStar { id_hex, .. } => format!("hanjiestar-{}", id_hex),
            Self::NonUrl(url) => non_url_canonical_id(url),
        }
    }

    pub fn button_label(&self) -> &'static str {
        match self {
            Self::WebPbn(_) => "Open ID",
            Self::HanjieStar { .. } => "Open URL",
            Self::NonUrl(_) => "Import .non",
        }
    }
}

/// Filter mode for solved puzzles in Browse Online.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SolvedFilter {
    #[default]
    Any,
    Unsolved,
    SolvedOnly,
}

impl SolvedFilter {
    pub fn next(self) -> Self {
        match self {
            Self::Any => Self::Unsolved,
            Self::Unsolved => Self::SolvedOnly,
            Self::SolvedOnly => Self::Any,
        }
    }

    pub fn button_label(self) -> &'static str {
        match self {
            Self::Any => "Solved: Any",
            Self::Unsolved => "Solved: Unsolved",
            Self::SolvedOnly => "Solved: Solved Only",
        }
    }

    pub fn summary_label(self) -> Option<&'static str> {
        match self {
            Self::Any => None,
            Self::Unsolved => Some("Unsolved Only"),
            Self::SolvedOnly => Some("Solved Only"),
        }
    }

    pub fn matches(self, is_solved: bool) -> bool {
        match self {
            Self::Any => true,
            Self::Unsolved => !is_solved,
            Self::SolvedOnly => is_solved,
        }
    }
}

/// Live search / browse query across all 3 online sources.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowseQuery {
    pub source: OnlineSource,
    /// Free text: keyword/title, `@author` / `by:author`, `#id`, or full puzzle/`.non` URL.
    pub search_text: String,

    // Shared + WebPBN filters
    pub size: SizeFilter,
    pub min_quality: QualityFilter,
    pub difficulty: DifficultyFilter,
    /// When true, restricts strictly to pure line-solvable puzzles (`guess=2` on WebPBN; local check on others).
    pub line_logic_only: bool,
    pub sort: SortOrder,

    // Hanjie-Star native filters
    pub hanjie_tag: HanjieTag,
    pub hanjie_sort: HanjieSort,

    // Nonogram-DB native filters
    pub nondb_collection: NonDbCollection,
    pub nondb_sort: NonDbSort,

    /// Hides puzzle titles in catalog results so artwork isn't spoiled before solving.
    pub spoiler_free: bool,
    /// Filters results against your permanent solved history (`Any`, `Unsolved`, or `SolvedOnly`).
    pub solved_filter: SolvedFilter,
    /// Zero-based UI page index.
    pub page: u32,
}

impl Default for BrowseQuery {
    fn default() -> Self {
        Self {
            source: OnlineSource::WebPbn,
            search_text: String::new(),
            size: SizeFilter::Any,
            min_quality: QualityFilter::Q40,
            difficulty: DifficultyFilter::Any,
            line_logic_only: true,
            sort: SortOrder::TopRated,
            hanjie_tag: HanjieTag::Any,
            hanjie_sort: HanjieSort::TopRated,
            nondb_collection: NonDbCollection::All,
            nondb_sort: NonDbSort::Collection,
            spoiler_free: false,
            solved_filter: SolvedFilter::Any,
            page: 0,
        }
    }
}

impl BrowseQuery {
    pub fn reset_filters(&mut self) {
        let src = self.source;
        let q = self.search_text.clone();
        *self = Self::default();
        self.source = src;
        self.search_text = q;
    }

    pub fn detect_direct_import(&self) -> Option<DirectImport> {
        parse_direct_import(&self.search_text, self.source)
    }

    pub fn summary_line(&self) -> String {
        let logic = if self.line_logic_only { "Line-Logic" } else { "All Logic" };
        match self.source {
            OnlineSource::WebPbn => format!(
                "Size: {}  |  Qual: {}  |  Diff: {}  |  {}  |  Sort: {}",
                self.size.label(),
                self.min_quality.label(),
                self.difficulty.label(),
                if self.line_logic_only { "Line-Logic" } else { "Unique" },
                self.sort.label()
            ),
            OnlineSource::HanjieStar => format!(
                "Size: {}  |  Tag: {}  |  {}  |  Sort: {}",
                self.size.label(),
                self.hanjie_tag.label(),
                logic,
                self.hanjie_sort.label()
            ),
            OnlineSource::NonogramDb => format!(
                "Collection: {}  |  {}  |  Sort: {}",
                self.nondb_collection.label(),
                logic,
                self.nondb_sort.label()
            ),
        }
    }

    pub fn build_webpbn_find_url(&self) -> String {
        let (min_sz, max_sz) = self.size.bounds();
        let min_q = self.min_quality.min_quarters();
        let (min_d, max_d) = self.difficulty.bounds();
        let guess = if self.line_logic_only { 2 } else { 0 };
        let unqual = if min_q == 0 { "&unqual=1" } else { "" };
        let undiff = if min_d == 0 { "&undiff=1" } else { "" };

        let trimmed = self.search_text.trim();
        let mut title_param = String::new();
        let mut author_param = String::new();
        if let Some(a) = strip_author_prefix(trimmed) {
            author_param = url_encode(a);
        } else if !trimmed.is_empty() && parse_direct_import(trimmed, self.source).is_none() {
            title_param = url_encode(trimmed);
        }

        format!(
            "https://webpbn.com/find.cgi?search=1&title={}&author={}&minsize={}&maxsize={}&mincolor=2&maxcolor=2&uniq=1&guess={}&blots=2&minqual={}&maxqual=20{}&mindiff={}&maxdiff={}{}&order={}&perpage=15&pageno={}",
            title_param,
            author_param,
            min_sz,
            max_sz,
            guess,
            min_q,
            unqual,
            min_d,
            max_d,
            undiff,
            self.sort.code(),
            self.page
        )
    }

    pub fn build_hanjiestar_list_url(&self, server_page: u32, author_id: Option<&str>) -> String {
        let (sort_key, desc) = self.hanjie_sort.query_params();
        let mut url = format!(
            "https://www.hanjie-star.com/en-us/picross-puzzles-list?page={}&sort={}&desc={}",
            server_page.max(1),
            sort_key,
            if desc { "true" } else { "false" }
        );
        if let Some((min_d, max_d)) = self.size.dim_bounds() {
            url.push_str(&format!(
                "&colsmin={}&colsmax={}&rowsmin={}&rowsmax={}",
                min_d, max_d, min_d, max_d
            ));
        }
        if let Some(tag_id) = self.hanjie_tag.tag_id() {
            url.push_str(&format!("&tag={}", tag_id));
        }
        if let Some(aid) = author_id {
            url.push_str(&format!("&author={}", aid));
        } else {
            let trimmed = self.search_text.trim();
            if !trimmed.is_empty()
                && strip_author_prefix(trimmed).is_none()
                && parse_direct_import(trimmed, self.source).is_none()
            {
                url.push_str(&format!("&title={}", url_encode(trimmed)));
            }
        }
        url
    }
}

/// A single browsable puzzle entry unified across WebPBN, Hanjie-Star, and Nonogram-DB.
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogEntry {
    pub source: OnlineSource,
    /// Stable local ID (`webpbn-21011`, `hanjiestar-<24hex>`, `nonogramdb-<slug>`).
    pub canonical_id: String,
    /// Short left-column badge/ID (`#21011`, `HS`, `QNon`, `GNon`, `PBN`).
    pub display_id: String,
    /// Download target (numeric ID for WebPBN, full puzzle URL for Hanjie-Star / Nonogram-DB).
    pub fetch_target: String,
    pub title: String,
    pub author: String,
    pub width: usize,
    pub height: usize,
    /// Quality rating out of 5.0 (WebPBN star rating when available).
    pub quality: Option<f32>,
    /// Difficulty rating out of 5.0 (WebPBN difficulty or estimated from Hanjie-Star pass rate).
    pub difficulty: Option<f32>,
    /// Source-specific honest metadata (e.g., `"30 cmts"`, `"432 hearts | 501 solved | 33% pass"`, `"QNonograms CC"`).
    pub extra_meta: String,
}

impl CatalogEntry {
    pub fn canonical_id(&self) -> &str {
        &self.canonical_id
    }
}

/// Events streamed back to the UI from background catalog & downloading threads.
#[derive(Debug, Clone)]
pub enum OnlineEvent {
    CatalogLoaded {
        source: OnlineSource,
        page: u32,
        total_pages: Option<u32>,
        entries: Vec<CatalogEntry>,
        has_next: bool,
    },
    Progress(String),
    PuzzleDownloaded {
        puzzle: Box<Puzzle>,
        auto_open: bool,
    },
    BatchFinished {
        added: usize,
        message: String,
    },
    Error(String),
}

fn strip_author_prefix(s: &str) -> Option<&str> {
    let trimmed = s.trim();
    if let Some(rest) = trimmed.strip_prefix('@') {
        let a = rest.trim();
        return (!a.is_empty()).then_some(a);
    }
    if trimmed.len() >= 3 && trimmed[..3].eq_ignore_ascii_case("by:") {
        let a = trimmed[3..].trim();
        return (!a.is_empty()).then_some(a);
    }
    if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("author:") {
        let a = trimmed[7..].trim();
        return (!a.is_empty()).then_some(a);
    }
    None
}

/// Parses a direct WebPBN ID or URL:
/// - `21011`, `#21011`
/// - `https://webpbn.com/play.cgi?id=21011`
/// - `https://webpbn.com/XMLpuz.cgi?id=21011`
/// - `https://webpbn.com/21011`
pub fn parse_direct_webpbn_id(input: &str) -> Option<u32> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    let stripped = s.strip_prefix('#').unwrap_or(s);
    if !stripped.is_empty() && stripped.chars().all(|c| c.is_ascii_digit()) {
        return stripped.parse::<u32>().ok().filter(|&n| n > 0);
    }

    let lower = s.to_ascii_lowercase();
    if lower.contains("webpbn.com") || lower.contains("id=") {
        if let Some(pos) = lower.find("id=") {
            let digits: String = s[pos + 3..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if !digits.is_empty() {
                return digits.parse::<u32>().ok().filter(|&n| n > 0);
            }
        }
        if let Some(last_seg) = s.trim_end_matches('/').rsplit('/').next() {
            if !last_seg.is_empty() && last_seg.chars().all(|c| c.is_ascii_digit()) {
                return last_seg.parse::<u32>().ok().filter(|&n| n > 0);
            }
        }
    }
    None
}

/// Parses a Hanjie-Star puzzle URL (`https://www.hanjie-star.com/.../<24-hex>`) or bare 24-hex ID.
pub fn parse_direct_hanjiestar(input: &str) -> Option<(String, String)> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    if is_hex_24(s) {
        let hex = s.to_ascii_lowercase();
        let url = format!("https://www.hanjie-star.com/en-us/picross-puzzles/p/{}", hex);
        return Some((hex, url));
    }
    let lower = s.to_ascii_lowercase();
    if lower.contains("hanjie-star.com") {
        let clean = s.split(['?', '#']).next().unwrap_or(s).trim_end_matches('/');
        if let Some(seg) = clean.rsplit('/').next() {
            if is_hex_24(seg) {
                let hex = seg.to_ascii_lowercase();
                return Some((hex, clean.to_string()));
            }
        }
    }
    None
}

fn is_hex_24(s: &str) -> bool {
    s.len() == 24 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Universal direct import detector across all 3 sources and any `.non` URL.
pub fn parse_direct_import(input: &str, active_source: OnlineSource) -> Option<DirectImport> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    let lower = s.to_ascii_lowercase();

    // 1. Any direct `.non` URL (`https://.../*.non`)
    if lower.starts_with("http://") || lower.starts_with("https://") {
        let path_part = lower.split(['?', '#']).next().unwrap_or(&lower);
        if path_part.ends_with(".non") {
            return Some(DirectImport::NonUrl(s.to_string()));
        }
    }

    // 2. Hanjie-Star URL or bare 24-hex ObjectId
    if let Some((id_hex, url)) = parse_direct_hanjiestar(s) {
        return Some(DirectImport::HanjieStar { id_hex, url });
    }

    // 3. Explicit `#12345` or `webpbn.com` URL (works on all tabs), or bare digits on WebPBN tab
    if s.starts_with('#') || lower.contains("webpbn.com") || active_source == OnlineSource::WebPbn {
        if let Some(id) = parse_direct_webpbn_id(s) {
            return Some(DirectImport::WebPbn(id));
        }
    }

    None
}

fn strip_non_ext(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    if bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".non") {
        Some(&s[..s.len() - 4])
    } else {
        None
    }
}

fn non_url_canonical_id(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let fname = path.rsplit('/').next().unwrap_or("puzzle");
    let stem = strip_non_ext(fname)
        .filter(|s| !s.is_empty())
        .unwrap_or("puzzle");
    let slug: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let url_lower = url.to_ascii_lowercase();
    if url_lower.contains("sprunth/nonogram-db") {
        // Keep collection prefix so duplicate basenames across collections never collide.
        let tail_raw = if let Some(pos) = path.to_ascii_lowercase().find("/db/") {
            &path[pos + 4..]
        } else {
            stem
        };
        let tail = strip_non_ext(tail_raw)
            .filter(|s| !s.is_empty())
            .unwrap_or(stem);
        let full_slug: String = tail
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        format!("nonogramdb-{}", full_slug)
    } else {
        format!("nonurl-{}", slug)
    }
}

fn build_agent() -> ureq::Agent {
    static SHARED_AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    SHARED_AGENT
        .get_or_init(|| {
            ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(10))
                .timeout_read(Duration::from_secs(15))
                .user_agent(USER_AGENT)
                .build()
        })
        .clone()
}

// =============================================================================
// ASYNC CATALOG SEARCH & DOWNLOAD WORKERS
// =============================================================================

/// Resolves a redownload target from a permanent `SolveRecord` ID and optional origin URL.
pub fn redownload_import_for(puzzle_id: &str, source_url: Option<&str>) -> Option<DirectImport> {
    if let Some(id_str) = puzzle_id.strip_prefix("webpbn-") {
        if let Ok(id) = id_str.parse::<u32>() {
            return Some(DirectImport::WebPbn(id));
        }
    }
    if let Some(url) = source_url {
        if let Some(imp) = parse_direct_import(url, OnlineSource::WebPbn) {
            return Some(imp);
        }
    }
    if let Some(hex) = puzzle_id.strip_prefix("hanjiestar-") {
        if hex.len() == 24 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let lower = hex.to_ascii_lowercase();
            return Some(DirectImport::HanjieStar {
                id_hex: lower.clone(),
                url: format!("https://www.hanjie-star.com/en-us/picross-puzzles/p/{}", lower),
            });
        }
    }
    None
}

/// Fetches a live filtered catalog page from the selected source in a background thread.
pub fn spawn_catalog_search(query: BrowseQuery) -> Receiver<OnlineEvent> {
    spawn_catalog_search_with_solved(query, HashSet::new())
}

/// Fetches a live filtered catalog page while applying `solved_filter` across full local indexes (Nonogram-DB).
pub fn spawn_catalog_search_with_solved(
    query: BrowseQuery,
    solved_ids: HashSet<String>,
) -> Receiver<OnlineEvent> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let agent = build_agent();
        match query.source {
            OnlineSource::WebPbn => run_webpbn_search(&agent, &query, &tx),
            OnlineSource::HanjieStar => run_hanjiestar_search(&agent, &query, &tx),
            OnlineSource::NonogramDb => run_nonogramdb_search(&agent, &query, &solved_ids, &tx),
        }
    });
    rx
}

fn run_webpbn_search(
    agent: &ureq::Agent,
    query: &BrowseQuery,
    tx: &mpsc::Sender<OnlineEvent>,
) {
    let url = query.build_webpbn_find_url();
    let _ = tx.send(OnlineEvent::Progress("Searching webpbn.com...".into()));

    let html = match agent.get(&url).call() {
        Ok(resp) => match resp.into_string() {
            Ok(s) => s,
            Err(e) => {
                let _ = tx.send(OnlineEvent::Error(format!("Read error: {}", e)));
                return;
            }
        },
        Err(e) => {
            let _ = tx.send(OnlineEvent::Error(format!(
                "Could not reach webpbn.com (check Wi-Fi): {}",
                e
            )));
            return;
        }
    };

    let entries = parse_find_catalog(&html);
    let has_next = html.contains(&format!("pageno={}", query.page + 1)) || entries.len() >= 15;
    let _ = tx.send(OnlineEvent::CatalogLoaded {
        source: OnlineSource::WebPbn,
        page: query.page,
        total_pages: None,
        entries,
        has_next,
    });
}

fn run_hanjiestar_search(
    agent: &ureq::Agent,
    query: &BrowseQuery,
    tx: &mpsc::Sender<OnlineEvent>,
) {
    let mut resolved_author: Option<String> = None;
    if let Some(author_name) = strip_author_prefix(query.search_text.trim()) {
        let _ = tx.send(OnlineEvent::Progress(format!(
            "Looking up author @{} on hanjie-star.com...",
            author_name
        )));
        match resolve_hanjiestar_author_id(agent, author_name) {
            Ok(Some(id)) => resolved_author = Some(id),
            Ok(None) => {
                let _ = tx.send(OnlineEvent::CatalogLoaded {
                    source: OnlineSource::HanjieStar,
                    page: 0,
                    total_pages: Some(1),
                    entries: Vec::new(),
                    has_next: false,
                });
                let _ = tx.send(OnlineEvent::Error(format!(
                    "No Hanjie-Star author matched \"@{}\".",
                    author_name
                )));
                return;
            }
            Err(e) => {
                let _ = tx.send(OnlineEvent::Error(format!(
                    "Could not reach hanjie-star.com: {}",
                    e
                )));
                return;
            }
        }
    }

    // Hanjie-Star serves 24 cards per server page; slice cleanly into 12-item UI pages so zero cards clip!
    let server_page = query.page / 2 + 1;
    let half = (query.page % 2) as usize;
    let url = query.build_hanjiestar_list_url(server_page, resolved_author.as_deref());
    let _ = tx.send(OnlineEvent::Progress("Searching hanjie-star.com...".into()));

    let html = match agent.get(&url).call() {
        Ok(resp) => match resp.into_string() {
            Ok(s) => s,
            Err(e) => {
                let _ = tx.send(OnlineEvent::Error(format!("Read error: {}", e)));
                return;
            }
        },
        Err(e) => {
            let _ = tx.send(OnlineEvent::Error(format!(
                "Could not reach hanjie-star.com (check Wi-Fi): {}",
                e
            )));
            return;
        }
    };

    let (all_cards, server_total_pages) = parse_hanjiestar_catalog(&html);
    let start = half * 12;
    let slice: Vec<CatalogEntry> = if start < all_cards.len() {
        all_cards[start..(start + 12).min(all_cards.len())].to_vec()
    } else {
        Vec::new()
    };

    let has_second_half = half == 0 && all_cards.len() > 12;
    let has_next_server = server_total_pages
        .map(|tp| server_page < tp)
        .unwrap_or(all_cards.len() >= 24);
    let has_next = has_second_half || has_next_server;
    let ui_total_pages = server_total_pages.map(|tp| {
        if tp == 1 && all_cards.len() <= 12 {
            1
        } else if server_page == tp && all_cards.len() <= 12 {
            tp.saturating_mul(2).saturating_sub(1).max(1)
        } else {
            tp.saturating_mul(2)
        }
    });

    let _ = tx.send(OnlineEvent::CatalogLoaded {
        source: OnlineSource::HanjieStar,
        page: query.page,
        total_pages: ui_total_pages,
        entries: slice,
        has_next,
    });
}

static NONDB_CACHE: OnceLock<Mutex<Option<Vec<CatalogEntry>>>> = OnceLock::new();

fn fetch_nonogramdb_tree(agent: &ureq::Agent) -> Result<Vec<CatalogEntry>, String> {
    let lock = NONDB_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = lock.lock() {
        if let Some(cached) = guard.as_ref() {
            return Ok(cached.clone());
        }
    }

    let api_url = "https://api.github.com/repos/Sprunth/nonogram-db/git/trees/master?recursive=1";
    let resp = agent
        .get(api_url)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("Could not reach GitHub nonogram-db: {}", e))?;
    let body = resp
        .into_string()
        .map_err(|e| format!("Read error: {}", e))?;

    let entries = parse_nonogramdb_tree_json(&body)?;
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(entries.clone());
    }
    Ok(entries)
}

fn run_nonogramdb_search(
    agent: &ureq::Agent,
    query: &BrowseQuery,
    solved_ids: &HashSet<String>,
    tx: &mpsc::Sender<OnlineEvent>,
) {
    let _ = tx.send(OnlineEvent::Progress(
        "Loading Sprunth/nonogram-db open .non archive...".into(),
    ));
    let all = match fetch_nonogramdb_tree(agent) {
        Ok(list) => list,
        Err(e) => {
            let _ = tx.send(OnlineEvent::Error(e));
            return;
        }
    };

    let needle = strip_author_prefix(query.search_text.trim())
        .unwrap_or(query.search_text.trim())
        .to_ascii_lowercase();
    let mut filtered: Vec<CatalogEntry> = all
        .into_iter()
        .filter(|e| match query.nondb_collection {
            NonDbCollection::All => true,
            NonDbCollection::QNonograms => e.display_id == "QNon",
            NonDbCollection::GNonograms => e.display_id == "GNon",
            NonDbCollection::WebPbnOpen => e.display_id == "PBN",
        })
        .filter(|e| {
            needle.is_empty()
                || e.title.to_ascii_lowercase().contains(&needle)
                || e.extra_meta.to_ascii_lowercase().contains(&needle)
                || e.canonical_id.to_ascii_lowercase().contains(&needle)
        })
        .filter(|e| query.solved_filter.matches(solved_ids.contains(&e.canonical_id)))
        .collect();

    match query.nondb_sort {
        NonDbSort::NameAsc => filtered.sort_by(|a, b| {
            a.title
                .to_ascii_lowercase()
                .cmp(&b.title.to_ascii_lowercase())
        }),
        NonDbSort::NameDesc => filtered.sort_by(|a, b| {
            b.title
                .to_ascii_lowercase()
                .cmp(&a.title.to_ascii_lowercase())
        }),
        NonDbSort::Collection => filtered.sort_by(|a, b| {
            a.display_id
                .cmp(&b.display_id)
                .then_with(|| a.title.to_ascii_lowercase().cmp(&b.title.to_ascii_lowercase()))
        }),
    }

    const PER_PAGE: usize = 12;
    let total_pages = filtered.len().max(1).div_ceil(PER_PAGE) as u32;
    let page = query.page.min(total_pages.saturating_sub(1));
    let start = page as usize * PER_PAGE;
    let end = (start + PER_PAGE).min(filtered.len());
    let slice = if start < filtered.len() {
        filtered[start..end].to_vec()
    } else {
        Vec::new()
    };

    let _ = tx.send(OnlineEvent::CatalogLoaded {
        source: OnlineSource::NonogramDb,
        page,
        total_pages: Some(total_pages),
        entries: slice,
        has_next: page + 1 < total_pages,
    });
}

/// Formats a catalog entry's display label while respecting Spoiler-Free Mode (`Hide Titles`).
pub fn entry_display_label(entry: &CatalogEntry, spoiler_free: bool) -> String {
    if spoiler_free {
        if entry.width > 0 && entry.height > 0 {
            format!("{} ({}×{})", entry.display_id, entry.width, entry.height)
        } else {
            format!("{} puzzle", entry.display_id)
        }
    } else {
        format!("\"{}\"", entry.title)
    }
}

/// Downloads and parses a single catalog entry from any of the 3 online sources.
pub fn spawn_fetch_entry(
    entry: CatalogEntry,
    data_dir: PathBuf,
    next_number: u32,
    auto_open: bool,
    require_line_logic: bool,
    spoiler_free: bool,
) -> Receiver<OnlineEvent> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let agent = build_agent();
        let label = entry_display_label(&entry, spoiler_free);
        let _ = tx.send(OnlineEvent::Progress(format!(
            "Downloading {} from {}...",
            label,
            entry.source.short_name()
        )));
        match fetch_and_verify_entry(&agent, &entry, next_number, require_line_logic) {
            Ok(puzzle) => {
                if let Err(e) = save_library_puzzle(&data_dir, &puzzle) {
                    let _ = tx.send(OnlineEvent::Error(format!("Save failed: {}", e)));
                    return;
                }
                let _ = tx.send(OnlineEvent::PuzzleDownloaded {
                    puzzle: Box::new(puzzle),
                    auto_open,
                });
            }
            Err(e) => {
                let _ = tx.send(OnlineEvent::Error(format!("{}: {}", label, e)));
            }
        }
    });
    rx
}

/// Downloads and opens a direct ID or URL entered into the search bar (WebPBN, Hanjie-Star, or any `.non` URL).
pub fn spawn_fetch_direct(
    target: DirectImport,
    data_dir: PathBuf,
    next_number: u32,
    require_line_logic: bool,
    auto_open: bool,
) -> Receiver<OnlineEvent> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let agent = build_agent();
        let entry = match &target {
            DirectImport::WebPbn(id) => CatalogEntry {
                source: OnlineSource::WebPbn,
                canonical_id: format!("webpbn-{}", id),
                display_id: format!("#{}", id),
                fetch_target: id.to_string(),
                title: format!("WebPBN #{}", id),
                author: "WebPBN".into(),
                width: 0,
                height: 0,
                quality: None,
                difficulty: None,
                extra_meta: String::new(),
            },
            DirectImport::HanjieStar { id_hex, url } => CatalogEntry {
                source: OnlineSource::HanjieStar,
                canonical_id: format!("hanjiestar-{}", id_hex),
                display_id: "HS".into(),
                fetch_target: url.clone(),
                title: format!("Hanjie-Star {}", &id_hex[..6]),
                author: "Hanjie-Star".into(),
                width: 0,
                height: 0,
                quality: None,
                difficulty: None,
                extra_meta: String::new(),
            },
            DirectImport::NonUrl(url) => {
                let title = title_from_non_url(url);
                CatalogEntry {
                    source: OnlineSource::NonogramDb,
                    canonical_id: non_url_canonical_id(url),
                    display_id: ".non".into(),
                    fetch_target: url.clone(),
                    title,
                    author: "Archive".into(),
                    width: 0,
                    height: 0,
                    quality: None,
                    difficulty: None,
                    extra_meta: String::new(),
                }
            }
        };

        let _ = tx.send(OnlineEvent::Progress(format!(
            "Loading {}...",
            entry.title
        )));
        match fetch_and_verify_entry(&agent, &entry, next_number, require_line_logic) {
            Ok(puzzle) => {
                if let Err(e) = save_library_puzzle(&data_dir, &puzzle) {
                    let _ = tx.send(OnlineEvent::Error(format!("Save failed: {}", e)));
                    return;
                }
                let _ = tx.send(OnlineEvent::PuzzleDownloaded {
                    puzzle: Box::new(puzzle),
                    auto_open,
                });
            }
            Err(e) => {
                let _ = tx.send(OnlineEvent::Error(format!("{}: {}", entry.title, e)));
            }
        }
    });
    rx
}

/// Batch-downloads all unseen puzzles currently displayed on the active catalog page (any source!).
pub fn spawn_fetch_batch(
    entries: Vec<CatalogEntry>,
    data_dir: PathBuf,
    existing_ids: HashSet<String>,
    start_number: u32,
    require_line_logic: bool,
    spoiler_free: bool,
) -> Receiver<OnlineEvent> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let agent = build_agent();
        let mut known = existing_ids;
        let mut next_num = start_number;
        let mut added = 0usize;
        let mut net_errors = 0usize;
        let mut filter_skips = 0usize;
        let todo: Vec<CatalogEntry> = entries
            .into_iter()
            .filter(|e| !known.contains(&e.canonical_id))
            .collect();
        let total = todo.len();

        for (i, entry) in todo.into_iter().enumerate() {
            let label = entry_display_label(&entry, spoiler_free);
            if tx
                .send(OnlineEvent::Progress(format!(
                    "Downloading {} ({}/{})...",
                    label,
                    i + 1,
                    total
                )))
                .is_err()
            {
                return;
            }
            if i > 0 {
                thread::sleep(Duration::from_millis(120));
            }
            match fetch_and_verify_entry(&agent, &entry, next_num, require_line_logic) {
                Ok(puzzle) => {
                    if save_library_puzzle(&data_dir, &puzzle).is_ok() {
                        known.insert(puzzle.id.clone());
                        next_num += 1;
                        added += 1;
                        if tx
                            .send(OnlineEvent::PuzzleDownloaded {
                                puzzle: Box::new(puzzle),
                                auto_open: false,
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                }
                Err(e) => {
                    if e.starts_with("Network error:") || e.starts_with("Read error:") {
                        net_errors += 1;
                    } else {
                        filter_skips += 1;
                    }
                }
            }
        }

        let message = if added > 0 {
            format!(
                "Downloaded {} puzzle{}.",
                added,
                if added == 1 { "" } else { "s" }
            )
        } else if total == 0 {
            "All puzzles on this page are already saved offline.".into()
        } else if net_errors > 0 && filter_skips == 0 {
            "Could not download puzzles (check Wi-Fi connection).".into()
        } else if net_errors > 0 {
            "Some downloads failed (check Wi-Fi); others were multi-color or needed lookahead.".into()
        } else {
            "Skipped puzzles that were multi-color or needed lookahead (turn off Line-Logic to allow).".into()
        };
        let _ = tx.send(OnlineEvent::BatchFinished { added, message });
    });
    rx
}

fn fetch_and_verify_entry(
    agent: &ureq::Agent,
    entry: &CatalogEntry,
    number: u32,
    require_line_logic: bool,
) -> Result<Puzzle, String> {
    match entry.source {
        OnlineSource::WebPbn => {
            let webpbn_id = entry
                .fetch_target
                .parse::<u32>()
                .map_err(|_| "Invalid WebPBN ID".to_string())?;
            let xml_url = format!("https://webpbn.com/XMLpuz.cgi?id={}", webpbn_id);
            let xml = agent
                .get(&xml_url)
                .call()
                .map_err(|e| format!("Network error: {}", e))?
                .into_string()
                .map_err(|e| format!("Read error: {}", e))?;
            let mut puzzle = parse_webpbn_xml(&xml, webpbn_id, number, require_line_logic)?;
            puzzle.quality_rating = entry.quality;
            if let Some(d) = entry.difficulty {
                puzzle.diff_rating = Some(d);
                puzzle.difficulty = (d.round() as u8).clamp(1, 5);
            }
            puzzle.added_at = now_unix_secs();
            puzzle.source_url = Some(format!("https://webpbn.com/play.cgi?id={}", webpbn_id));
            Ok(puzzle)
        }
        OnlineSource::HanjieStar => {
            let html = agent
                .get(&entry.fetch_target)
                .call()
                .map_err(|e| format!("Network error: {}", e))?
                .into_string()
                .map_err(|e| format!("Read error: {}", e))?;
            let id_hex = entry
                .canonical_id
                .strip_prefix("hanjiestar-")
                .unwrap_or(&entry.canonical_id);
            let mut puzzle =
                parse_hanjiestar_puzzle_html(&html, id_hex, number, require_line_logic)?;
            if puzzle.author == "Hanjie-Star" && !entry.author.is_empty() {
                puzzle.author = entry.author.clone();
            }
            if let Some(d) = entry.difficulty {
                puzzle.diff_rating = Some(d);
                puzzle.difficulty = (d.round() as u8).clamp(1, 5);
            }
            puzzle.added_at = now_unix_secs();
            puzzle.source_url = Some(entry.fetch_target.clone());
            Ok(puzzle)
        }
        OnlineSource::NonogramDb => {
            let text = agent
                .get(&entry.fetch_target)
                .call()
                .map_err(|e| format!("Network error: {}", e))?
                .into_string()
                .map_err(|e| format!("Read error: {}", e))?;
            let mut puzzle = Puzzle::parse_non_with_options(
                entry.canonical_id.clone(),
                number,
                &text,
                require_line_logic,
            )?;
            if puzzle.title.starts_with("Puzzle ") && !entry.title.is_empty() {
                puzzle.title = entry.title.clone();
            }
            puzzle.added_at = now_unix_secs();
            puzzle.source_url = Some(entry.fetch_target.clone());
            Ok(puzzle)
        }
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// =============================================================================
// LOCAL LIBRARY STORAGE
// =============================================================================

/// Deterministic canonical ID for a sideloaded `.non` file, completely independent of
/// scan order or whether sibling folders/root contain a same-named file.
pub fn local_non_puzzle_id(stem: &str, disk_folder: Option<&str>) -> String {
    match disk_folder {
        Some(folder) if !folder.is_empty() => format!("local-{}--{}", stem, folder),
        _ => format!("local-{}", stem),
    }
}

/// Loads all locally cached downloaded puzzles (`*.json`) AND user-dropped `.non` files
/// from `<data_dir>/library/` (including one level of user subfolders as shelf names).
pub fn load_local_library(data_dir: &Path, start_number: u32) -> Vec<Puzzle> {
    let lib_dir = data_dir.join("library");
    let Ok(entries) = fs::read_dir(&lib_dir) else {
        return Vec::new();
    };

    let mut files: Vec<(PathBuf, Option<String>)> = Vec::new();
    for ent in entries.flatten() {
        let path = ent.path();
        let is_hidden = path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.starts_with('.'));
        if is_hidden {
            continue;
        }
        if path.is_file() {
            files.push((path, None));
        } else if path.is_dir() {
            let folder_name = path
                .file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.to_string());
            if let Ok(sub_entries) = fs::read_dir(&path) {
                for sub in sub_entries.flatten() {
                    let sp = sub.path();
                    let sub_hidden = sp
                        .file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|n| n.starts_with('.'));
                    if !sub_hidden && sp.is_file() {
                        files.push((sp, folder_name.clone()));
                    }
                }
            }
        }
    }
    // Load root library files first, then subfolders deterministically.
    files.sort_by(|a, b| a.1.is_some().cmp(&b.1.is_some()).then_with(|| a.0.cmp(&b.0)));

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut next_num = start_number;

    for (path, disk_folder) in files {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let loaded = match ext.as_str() {
            "json" => crate::load_json_with_backup::<Puzzle>(&path).map(|(p, _)| p),
            "non" => {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("local");
                let id = local_non_puzzle_id(stem, disk_folder.as_deref());
                fs::read_to_string(&path)
                    .ok()
                    .and_then(|s| Puzzle::parse_non_lazy(id, next_num, &s).ok())
            }
            _ => None,
        };

        if let Some(mut p) = loaded {
            if seen.insert(p.id.clone()) {
                p.number = next_num;
                if disk_folder.is_some() {
                    p.disk_folder = disk_folder;
                }
                next_num += 1;
                out.push(p);
            }
        }
    }
    out
}

/// Removes a downloaded/sideloaded puzzle file from `<data_dir>/library/` (and subfolders)
/// WITHOUT deleting its saved progress sheet or permanent solved record.
pub fn remove_library_puzzle_file(
    data_dir: &Path,
    puzzle_id: &str,
    disk_folder: Option<&str>,
) {
    let lib_dir = data_dir.join("library");
    let safe_id: String = puzzle_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let suffix = format!("_{}.json", safe_id);
    let suffix_bak = format!("_{}.json.bak", safe_id);
    let exact_json = format!("{}.json", safe_id);
    let exact_bak = format!("{}.json.bak", safe_id);
    let (local_non, local_folder_filter): (Option<String>, Option<&str>) =
        if let Some(rest) = puzzle_id.strip_prefix("local-") {
            if let Some(folder) = disk_folder.filter(|f| !f.is_empty()) {
                let folder_suffix = format!("--{}", folder);
                let stem = rest.strip_suffix(&folder_suffix).unwrap_or(rest);
                (Some(format!("{}.non", stem)), Some(folder))
            } else {
                (Some(format!("{}.non", rest)), None)
            }
        } else {
            (None, None)
        };
    let is_local_non = local_non.is_some();

    let mut dirs: Vec<(PathBuf, Option<String>)> = vec![(lib_dir.clone(), None)];
    if let Ok(entries) = fs::read_dir(&lib_dir) {
        for ent in entries.flatten() {
            let ep = ent.path();
            if ep.is_dir() {
                let Some(fname) = ep.file_name().and_then(|s| s.to_str()).map(|s| s.to_string()) else {
                    continue;
                };
                if fname.starts_with('.') {
                    continue;
                }
                dirs.push((ep, Some(fname)));
            }
        }
    }

    for (dir, dir_folder) in dirs {
        if let Ok(entries) = fs::read_dir(&dir) {
            for ent in entries.flatten() {
                let p = ent.path();
                if !p.is_file() {
                    continue;
                }
                let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if fname.starts_with('.') {
                    continue;
                }
                let non_match = is_local_non
                    && local_non
                        .as_deref()
                        .is_some_and(|exp| fname.eq_ignore_ascii_case(exp))
                    && dir_folder.as_deref() == local_folder_filter;
                let numbered_json = fname
                    .strip_suffix(&suffix)
                    .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
                let numbered_bak = fname
                    .strip_suffix(&suffix_bak)
                    .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
                if numbered_json
                    || numbered_bak
                    || fname == exact_json
                    || fname == exact_bak
                    || non_match
                {
                    let _ = fs::remove_file(&p);
                }
            }
        }
    }
}

pub fn save_library_puzzle(data_dir: &Path, puzzle: &Puzzle) -> std::io::Result<()> {
    let lib_dir = data_dir.join("library");
    fs::create_dir_all(&lib_dir)?;
    let safe_id: String = puzzle
        .id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let filename = format!("{:04}_{}.json", puzzle.number, safe_id);
    let json = serde_json::to_string_pretty(puzzle).map_err(std::io::Error::other)?;
    crate::write_atomic_with_backup(&lib_dir.join(filename), json.as_bytes(), true)
}

// =============================================================================
// SOURCE #1 PARSER: WEBPBN (webpbn.com)
// =============================================================================

/// Parses WebPBN `find.cgi` HTML table rows into unified `CatalogEntry` records.
pub fn parse_find_catalog(html: &str) -> Vec<CatalogEntry> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut rest = html;

    while let Some(tr_start) = rest.find("<tr>") {
        let after_tr = &rest[tr_start + 4..];
        let Some(tr_end) = after_tr.find("</tr>") else {
            break;
        };
        let row = &after_tr[..tr_end];
        rest = &after_tr[tr_end + 5..];

        let Some(play_pos) = row.find("play.cgi?id=") else {
            continue;
        };
        let after_id = &row[play_pos + 12..];
        let id_str: String = after_id.chars().take_while(|c| c.is_ascii_digit()).collect();
        let Ok(webpbn_id) = id_str.parse::<u32>() else {
            continue;
        };
        if webpbn_id == 0 || !seen.insert(webpbn_id) {
            continue;
        }

        let title = if let Some(gt) = after_id.find('>') {
            let t_start = &after_id[gt + 1..];
            if let Some(a_end) = t_start.find("</a>") {
                let raw = collapse_ws(&unescape_xml(&t_start[..a_end]));
                let prefix = format!("#{}:", webpbn_id);
                raw.strip_prefix(&prefix)
                    .map(|s| s.trim().to_string())
                    .unwrap_or(raw)
            } else {
                format!("WebPBN #{}", webpbn_id)
            }
        } else {
            format!("WebPBN #{}", webpbn_id)
        };

        let mut stars: Vec<Option<f32>> = Vec::new();
        let mut s_scan = row;
        while let Some(sp) = s_scan.find("img/star") {
            let after_star = &s_scan[sp + 8..];
            let digits: String = after_star
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(q) = digits.parse::<u32>() {
                stars.push((q > 0).then(|| q as f32 / 4.0));
            }
            s_scan = after_star;
        }
        let quality = stars.first().copied().flatten();
        let difficulty = stars.get(1).copied().flatten();

        let comments = if let Some(rp) = row.find("read.cgi?") {
            let after_r = &row[rp..];
            if let Some(gt) = after_r.find('>') {
                let inner = &after_r[gt + 1..];
                if let Some(a_end) = inner.find("</a>") {
                    inner[..a_end].trim().parse::<u32>().unwrap_or(0)
                } else {
                    0
                }
            } else {
                0
            }
        } else {
            0
        };

        let (width, height) = extract_dims_from_row(row).unwrap_or((0, 0));

        let author = if let Some(last_td) = row.rfind("<td>") {
            let td_body = &row[last_td + 4..];
            let td_clean = td_body.split("</td>").next().unwrap_or(td_body);
            let plain = collapse_ws(&unescape_xml(&strip_html_tags(td_clean)));
            plain
                .split('(')
                .next()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or(plain)
        } else {
            "WebPBN".into()
        };

        let extra_meta = if comments > 0 {
            format!("{} cmts", comments)
        } else {
            String::new()
        };

        out.push(CatalogEntry {
            source: OnlineSource::WebPbn,
            canonical_id: format!("webpbn-{}", webpbn_id),
            display_id: format!("#{}", webpbn_id),
            fetch_target: webpbn_id.to_string(),
            title,
            author,
            width,
            height,
            quality,
            difficulty,
            extra_meta,
        });
    }

    out
}

/// Clean zero-dependency parser for Jan Wolter's official WebPBN XML (`pbn-0.3.dtd`).
pub fn parse_webpbn_xml(
    xml: &str,
    webpbn_id: u32,
    number: u32,
    require_line_logic: bool,
) -> Result<Puzzle, String> {
    let color_count = xml.matches("<color ").count();
    if color_count > 2 {
        return Err("Multi-color puzzle (this app is monochrome black & white)".into());
    }

    let title = extract_tag_text(xml, "title")
        .map(unescape_xml)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("WebPBN #{}", webpbn_id));
    let author = extract_tag_text(xml, "author")
        .map(unescape_xml)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "WebPBN".into());

    let col_block = extract_clues_block(xml, "columns")
        .ok_or_else(|| "Puzzle not found or missing columns".to_string())?;
    let row_block = extract_clues_block(xml, "rows")
        .ok_or_else(|| "Puzzle not found or missing rows".to_string())?;

    let col_clues = parse_xml_clue_lines(col_block)?;
    let row_clues = parse_xml_clue_lines(row_block)?;

    let width = col_clues.len();
    let height = row_clues.len();
    let area = crate::puzzle::validate_nonogram_clues(width, height, &row_clues, &col_clues)?;

    let solution = match solve_line_logic(width, height, &row_clues, &col_clues) {
        Some(sol) => sol,
        None if !require_line_logic => vec![false; area],
        None => {
            return Err("Requires lookahead/guessing (turn off Line-Logic in Filters to load)".into());
        }
    };

    let difficulty = area_difficulty(width, height);
    Ok(Puzzle {
        id: format!("webpbn-{}", webpbn_id),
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
        width,
        height,
        row_clues,
        col_clues,
        solution,
    })
}

// =============================================================================
// SOURCE #2 PARSER: HANJIE-STAR (hanjie-star.com)
// =============================================================================

fn resolve_hanjiestar_author_id(
    agent: &ureq::Agent,
    author_name: &str,
) -> Result<Option<String>, String> {
    let url = format!(
        "https://www.hanjie-star.com/en-us/search/players?s={}",
        url_encode(author_name)
    );
    let html = agent
        .get(&url)
        .call()
        .map_err(|e| format!("Network error: {}", e))?
        .into_string()
        .map_err(|e| format!("Read error: {}", e))?;
    Ok(parse_hanjiestar_player_id(&html, author_name))
}

pub fn parse_hanjiestar_player_id(html: &str, query: &str) -> Option<String> {
    let needle = query.trim().to_ascii_lowercase();
    let mut first_id: Option<String> = None;
    let mut rest = html;

    while let Some(pos) = rest.find("data-id=\"") {
        let after = &rest[pos + 9..];
        let Some(q_end) = after.find('"') else {
            break;
        };
        let id = &after[..q_end];
        rest = &after[q_end + 1..];
        if !is_hex_24(id) {
            continue;
        }
        if first_id.is_none() {
            first_id = Some(id.to_ascii_lowercase());
        }
        // Prefer an exact case-insensitive username match inside `<h6 class="content">...</h6>`.
        let window = &rest[..rest.len().min(600)];
        if let Some(h6_pos) = window.find("<h6 class=\"content\">") {
            let after_h6 = &window[h6_pos + 20..];
            if let Some(h6_end) = after_h6.find("</h6>") {
                let name = collapse_ws(&unescape_xml(&after_h6[..h6_end])).to_ascii_lowercase();
                if name == needle {
                    return Some(id.to_ascii_lowercase());
                }
            }
        }
    }
    first_id
}

/// Parses Hanjie-Star `/en-us/picross-puzzles-list` HTML cards and total server page count.
pub fn parse_hanjiestar_catalog(html: &str) -> (Vec<CatalogEntry>, Option<u32>) {
    let total_pages = extract_attr_value(html, "data-pagination-count-pages")
        .and_then(|s| s.parse::<u32>().ok());

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut rest = html;

    while let Some(start) = rest.find("<a class=\"item item-full\"") {
        let after = &rest[start..];
        let Some(end) = after.find("</a>") else {
            break;
        };
        let card = &after[..end + 4];
        rest = &after[end + 4..];

        let Some(raw_href) = extract_attr_value(card, "href") else {
            continue;
        };
        let full_url = if raw_href.starts_with("http") {
            raw_href.to_string()
        } else {
            format!("https://www.hanjie-star.com{}", raw_href)
        };

        let Some((id_hex, _)) = parse_direct_hanjiestar(&full_url) else {
            continue;
        };
        if !seen.insert(id_hex.clone()) {
            continue;
        }

        let title = extract_between(card, "<h6 class=\"title\">", "</h6>")
            .map(|s| collapse_ws(&unescape_xml(s)))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Hanjie-Star {}", &id_hex[..6]));

        let series = extract_between(card, "<div class=\"desc\">", "</div>")
            .map(|s| collapse_ws(&unescape_xml(s)))
            .filter(|s| !s.is_empty());

        let author = extract_between(card, "<b>Author</b>", "</div>")
            .map(|s| collapse_ws(&unescape_xml(&strip_html_tags(s))))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Hanjie-Star".into());

        let (width, height) = extract_between(card, "<b>Size</b>", "</div>")
            .and_then(|s| parse_wxh(s.trim()))
            .unwrap_or((0, 0));

        let hearts = extract_between(card, "fa-heart\"></i>", "</span>")
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(0);

        let tooltip = extract_attr_value(card, "title")
            .map(unescape_xml)
            .unwrap_or_default();
        let solved_cnt = extract_between(&tooltip, "<b>Solved</b>", "<br")
            .and_then(|s| s.trim().parse::<u32>().ok());
        let pass_rate = extract_between(&tooltip, "<b>Resolution Rate</b>", "%")
            .and_then(|s| s.trim().parse::<f32>().ok());

        let difficulty = pass_rate.map(|pct| match pct {
            p if p >= 85.0 => 1.5,
            p if p >= 68.0 => 2.25,
            p if p >= 48.0 => 3.0,
            p if p >= 30.0 => 3.75,
            _ => 4.5,
        });

        let mut parts = Vec::new();
        if hearts > 0 {
            parts.push(format!("{} hearts", hearts));
        }
        if let Some(sc) = solved_cnt {
            parts.push(format!("{} solved", sc));
        }
        if let Some(pr) = pass_rate {
            parts.push(format!("{:.0}% pass", pr));
        }
        if let Some(ser) = series {
            if !title.to_ascii_lowercase().contains(&ser.to_ascii_lowercase()) {
                parts.push(ser);
            }
        }

        out.push(CatalogEntry {
            source: OnlineSource::HanjieStar,
            canonical_id: format!("hanjiestar-{}", id_hex),
            display_id: "HS".into(),
            fetch_target: full_url,
            title,
            author,
            width,
            height,
            quality: None,
            difficulty,
            extra_meta: parts.join("  |  "),
        });
    }

    (out, total_pages)
}

/// Parses an individual Hanjie-Star puzzle page (`<div id="puzzle-play" data-rows-hints=... data-cols-hints=...>`).
pub fn parse_hanjiestar_puzzle_html(
    html: &str,
    id_hex: &str,
    number: u32,
    require_line_logic: bool,
) -> Result<Puzzle, String> {
    let play_pos = html
        .find("id=\"puzzle-play\"")
        .ok_or_else(|| "Puzzle grid not found on Hanjie-Star page".to_string())?;
    let play_tag_end = html[play_pos..]
        .find('>')
        .map(|i| play_pos + i + 1)
        .ok_or_else(|| "Malformed puzzle-play element".to_string())?;
    let play_tag = &html[play_pos..play_tag_end];

    let rows_raw = extract_attr_value(play_tag, "data-rows-hints")
        .ok_or_else(|| "Missing data-rows-hints".to_string())?;
    let cols_raw = extract_attr_value(play_tag, "data-cols-hints")
        .ok_or_else(|| "Missing data-cols-hints".to_string())?;

    let row_clues = parse_semicolon_clues(rows_raw)?;
    let col_clues = parse_semicolon_clues(cols_raw)?;

    let width = col_clues.len();
    let height = row_clues.len();
    let area = crate::puzzle::validate_nonogram_clues(width, height, &row_clues, &col_clues)?;

    let title = extract_between(html, "<h1>", "</h1>")
        .map(|s| collapse_ws(&unescape_xml(&strip_html_tags(s))))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("Hanjie-Star {}", &id_hex[..id_hex.len().min(6)]));

    let author = extract_between(html, "<title>", "</title>")
        .map(unescape_xml)
        .and_then(|t| {
            let after = t.split("created by \"").nth(1)?;
            after.split('"').next().map(|s| s.trim().to_string())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Hanjie-Star".into());

    let solution = match solve_line_logic(width, height, &row_clues, &col_clues) {
        Some(sol) => sol,
        None if !require_line_logic => vec![false; area],
        None => {
            return Err("Requires lookahead/guessing (turn off Line-Logic in Filters to load)".into());
        }
    };

    let difficulty = area_difficulty(width, height);
    Ok(Puzzle {
        id: format!("hanjiestar-{}", id_hex.to_ascii_lowercase()),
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
        width,
        height,
        row_clues,
        col_clues,
        solution,
    })
}

fn parse_semicolon_clues(raw: &str) -> Result<Vec<Vec<u16>>, String> {
    let mut out = Vec::new();
    for line in raw.split(';') {
        let mut counts = Vec::new();
        for tok in line.split(',') {
            let t = tok.trim();
            if t.is_empty() {
                continue;
            }
            let n = t
                .parse::<u16>()
                .map_err(|_| format!("Invalid Hanjie-Star clue number '{}'", t))?;
            if n > 0 {
                counts.push(n);
            }
        }
        out.push(counts);
    }
    Ok(out)
}

// =============================================================================
// SOURCE #3 PARSER: NONOGRAM-DB (github.com/Sprunth/nonogram-db)
// =============================================================================

#[derive(Deserialize)]
struct GitTreeResp {
    tree: Vec<GitTreeItem>,
}

#[derive(Deserialize)]
struct GitTreeItem {
    path: String,
    #[serde(rename = "type")]
    kind: String,
}

pub fn parse_nonogramdb_tree_json(json: &str) -> Result<Vec<CatalogEntry>, String> {
    let parsed: GitTreeResp =
        serde_json::from_str(json).map_err(|e| format!("Invalid GitHub tree JSON: {}", e))?;
    let mut out = Vec::new();

    for item in parsed.tree {
        if item.kind != "blob" || !has_non_ext(&item.path) {
            continue;
        }
        let encoded_path = item
            .path
            .split('/')
            .map(url_encode_path_segment)
            .collect::<Vec<_>>()
            .join("/");
        let raw_url = format!(
            "https://raw.githubusercontent.com/Sprunth/nonogram-db/master/{}",
            encoded_path
        );
        let (badge, coll_name, author) = if item.path.contains("/qnonograms/") {
            ("QNon", "QNonograms Open", "QNonograms")
        } else if item.path.contains("/gnonograms/") {
            ("GNon", "GNonograms CC-BY-SA", "GNonograms")
        } else if item.path.contains("/webpbn/") {
            ("PBN", "WebPBN CC-BY", "WebPBN CC-BY")
        } else {
            (".non", "Nonogram-DB", "Archive")
        };

        let fname = item.path.rsplit('/').next().unwrap_or(&item.path);
        let stem = strip_non_ext(fname).unwrap_or(fname);
        let title = prettify_non_stem(stem);

        out.push(CatalogEntry {
            source: OnlineSource::NonogramDb,
            canonical_id: non_url_canonical_id(&raw_url),
            display_id: badge.into(),
            fetch_target: raw_url,
            title,
            author: author.into(),
            width: 0,
            height: 0,
            quality: None,
            difficulty: None,
            extra_meta: format!("{}  |  .non", coll_name),
        });
    }

    Ok(out)
}

fn prettify_non_stem(stem: &str) -> String {
    let words: Vec<String> = stem
        .split(['_', '-'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut ch = w.chars();
            match ch.next() {
                Some(first) => first.to_uppercase().collect::<String>() + ch.as_str(),
                None => String::new(),
            }
        })
        .collect();
    if words.is_empty() {
        stem.to_string()
    } else {
        words.join(" ")
    }
}

// =============================================================================
// SHARED HTML / XML HELPERS
// =============================================================================

fn area_difficulty(width: usize, height: usize) -> u8 {
    match width * height {
        0..=80 => 1,
        81..=160 => 2,
        161..=260 => 3,
        261..=480 => 4,
        _ => 5,
    }
}

fn parse_wxh(s: &str) -> Option<(usize, usize)> {
    let (w_s, h_s) = s.split_once('x').or_else(|| s.split_once('X'))?;
    let w = w_s.trim().parse::<usize>().ok()?;
    let h = h_s.trim().parse::<usize>().ok()?;
    if w > 0 && h > 0 && w <= 200 && h <= 200 {
        Some((w, h))
    } else {
        None
    }
}

fn extract_dims_from_row(row: &str) -> Option<(usize, usize)> {
    let mut scan = row;
    while let Some(td) = scan.find("<td>") {
        let body = &scan[td + 4..];
        let end = body.find("</td>")?;
        if let Some(dims) = parse_wxh(body[..end].trim()) {
            return Some(dims);
        }
        scan = &body[end + 5..];
    }
    None
}

fn extract_between<'a>(haystack: &'a str, start_pat: &str, end_pat: &str) -> Option<&'a str> {
    let s = haystack.find(start_pat)? + start_pat.len();
    let e = haystack[s..].find(end_pat)? + s;
    Some(&haystack[s..e])
}

fn extract_attr_value<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
    let pat = format!("{}=\"", attr);
    let mut offset = 0;
    while let Some(rel) = tag[offset..].find(&pat) {
        let pos = offset + rel;
        let boundary_ok = pos == 0 || tag.as_bytes()[pos - 1].is_ascii_whitespace();
        if boundary_ok {
            let s = pos + pat.len();
            let e = tag[s..].find('"')? + s;
            return Some(&tag[s..e]);
        }
        offset = pos + pat.len();
    }
    None
}

fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn extract_tag_text<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{}>", tag);
    let close = format!("</{}>", tag);
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim())
}

fn extract_clues_block<'a>(xml: &'a str, kind: &str) -> Option<&'a str> {
    let marker = format!("<clues type=\"{}\">", kind);
    let start = xml.find(&marker)? + marker.len();
    let end = xml[start..].find("</clues>")? + start;
    Some(&xml[start..end])
}

fn parse_xml_clue_lines(block: &str) -> Result<Vec<Vec<u16>>, String> {
    let mut lines = Vec::new();
    let mut rest = block;

    while let Some(pos) = rest.find("<line") {
        let after = &rest[pos + 5..];
        let Some(gt) = after.find('>') else {
            return Err("Malformed <line> tag".into());
        };
        if gt > 0 && after.as_bytes()[gt - 1] == b'/' {
            lines.push(Vec::new());
            rest = &after[gt + 1..];
            continue;
        }
        let body_start = &after[gt + 1..];
        let Some(end_pos) = body_start.find("</line>") else {
            return Err("Unclosed <line> tag".into());
        };
        let line_body = &body_start[..end_pos];
        let mut counts = Vec::new();
        let mut c_rest = line_body;
        while let Some(c_pos) = c_rest.find("<count") {
            let c_after = &c_rest[c_pos + 6..];
            let Some(c_gt) = c_after.find('>') else {
                break;
            };
            let val_start = &c_after[c_gt + 1..];
            let Some(c_end) = val_start.find("</count>") else {
                break;
            };
            let raw = val_start[..c_end].trim();
            if let Ok(n) = raw.parse::<u16>() {
                if n > 0 {
                    counts.push(n);
                }
            }
            c_rest = &val_start[c_end + 8..];
        }
        lines.push(counts);
        rest = &body_start[end_pos + 7..];
    }

    Ok(lines)
}

fn has_non_ext(path: &str) -> bool {
    strip_non_ext(path).is_some()
}

fn percent_decode_basic(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn title_from_non_url(url: &str) -> String {
    let clean = url.split(['?', '#']).next().unwrap_or(url);
    let last = clean.rsplit('/').next().unwrap_or("");
    let decoded = percent_decode_basic(last);
    let stem = strip_non_ext(&decoded).unwrap_or(&decoded).trim();
    if stem.is_empty() {
        "Direct .non Import".into()
    } else {
        prettify_non_stem(stem)
    }
}

fn url_encode_path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn unescape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';') else {
            out.push('&');
            rest = after;
            continue;
        };
        let entity = &after[..semi];
        if entity.is_empty() || entity.len() > 12 {
            out.push('&');
            rest = after;
            continue;
        }
        let decoded_str = match entity {
            "amp" => Some("&"),
            "lt" => Some("<"),
            "gt" => Some(">"),
            "quot" => Some("\""),
            "apos" => Some("'"),
            "nbsp" => Some(" "),
            "rsquo" | "lsquo" => Some("'"),
            "rdquo" | "ldquo" => Some("\""),
            "mdash" => Some("—"),
            "ndash" => Some("–"),
            "hellip" => Some("..."),
            _ => None,
        };
        if let Some(txt) = decoded_str {
            out.push_str(txt);
            rest = &after[semi + 1..];
            continue;
        }
        let numeric = if let Some(hex) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
            u32::from_str_radix(hex, 16).ok()
        } else if let Some(dec) = entity.strip_prefix('#') {
            dec.parse::<u32>().ok()
        } else {
            None
        };
        if let Some(code) = numeric.filter(|&c| c >= 0x20) {
            if let Some(ch) = char::from_u32(code) {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::{extract_attr_value, remove_library_puzzle_file, strip_author_prefix};

    #[test]
    fn strip_author_prefix_is_case_insensitive_and_trims() {
        assert_eq!(strip_author_prefix("@alice"), Some("alice"));
        assert_eq!(strip_author_prefix("By: Bob Smith"), Some("Bob Smith"));
        assert_eq!(strip_author_prefix("AUTHOR: Carol"), Some("Carol"));
        assert_eq!(strip_author_prefix("  by:  Dave "), Some("Dave"));
        assert_eq!(strip_author_prefix("@   "), None);
        assert_eq!(strip_author_prefix("by:"), None);
        assert_eq!(strip_author_prefix("author:  "), None);
        assert_eq!(strip_author_prefix("butterfly"), None);
    }

    #[test]
    fn remove_library_file_handles_double_dash_stems_and_strict_json_prefix() {
        let tmp = std::env::temp_dir().join("sumi_test_remove_library_file");
        let _ = std::fs::remove_dir_all(&tmp);
        let lib = tmp.join("library");
        let pack = lib.join("Pack");
        std::fs::create_dir_all(&pack).unwrap();

        let root_non = lib.join("cat--cute.non");
        let sub_non = pack.join("cat--cute.non");
        let exact_json = lib.join("0001_webpbn-5.json");
        let decoy_json = lib.join("0002_custom_webpbn-5.json");
        std::fs::write(&root_non, "dummy").unwrap();
        std::fs::write(&sub_non, "dummy").unwrap();
        std::fs::write(&exact_json, "{}").unwrap();
        std::fs::write(&decoy_json, "{}").unwrap();

        // Deleting root `.non` with `--` in stem removes root only.
        remove_library_puzzle_file(&tmp, "local-cat--cute", None);
        assert!(!root_non.exists());
        assert!(sub_non.exists());

        // Deleting subfolder `.non` removes subfolder copy cleanly.
        remove_library_puzzle_file(&tmp, "local-cat--cute--Pack", Some("Pack"));
        assert!(!sub_non.exists());

        // Deleting `webpbn-5` removes `0001_webpbn-5.json` without touching `0002_custom_webpbn-5.json`.
        remove_library_puzzle_file(&tmp, "webpbn-5", None);
        assert!(!exact_json.exists());
        assert!(decoy_json.exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn extract_attr_value_requires_word_boundary() {
        let tag = r#"<div data-title="wrong" subtitle="nope" title="right" href="https://example.com">"#;
        assert_eq!(extract_attr_value(tag, "title"), Some("right"));
        assert_eq!(extract_attr_value(tag, "href"), Some("https://example.com"));
        let start_tag = r#"title="leading""#;
        assert_eq!(extract_attr_value(start_tag, "title"), Some("leading"));
        assert_eq!(extract_attr_value(r#"data-title="only""#, "title"), None);
    }
}
