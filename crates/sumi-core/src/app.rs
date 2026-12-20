use crate::gesture::{ActiveGesture, ActiveTool, GestureUpdate};
use crate::history::PuzzleDoc;
use crate::layout::{PixelRect, PuzzleLayout, ScreenSize, Viewport};
use crate::library::{
    build_library_items, folder_summary, FolderFilter, LibraryItem, LibraryMeta, LocalQuery,
    LocalStatusFilter,
};
use crate::online::{
    entry_display_label, load_local_library, redownload_import_for, remove_library_puzzle_file,
    spawn_catalog_search_with_solved, spawn_fetch_batch, spawn_fetch_direct, spawn_fetch_entry,
    BrowseQuery, CatalogEntry, DirectImport, OnlineEvent, OnlineSource,
};
use crate::prefs::{
    ButtonDoubleTapAction, ButtonHoldAction, ButtonTapAction, ClockMode, ColorTheme, DesignStyle,
    FrontlightState, Preferences, RotationMode, SleepScreen, StylusAction, TimerMode,
    MAX_FILL_PERCENT, MAX_NIB_MM, MIN_FILL_PERCENT, MIN_NIB_MM,
};
use crate::puzzle::{starter_folio, Puzzle};
use crate::render::{
    FoldersClick, HitRegion, IndexClick, KeyboardLayer, LightModalClick,
    LightSliderTarget, MenuAction, OnlineClick, PrefClick, PrefKeypad, PrefsTab, RefreshKind,
    RefreshRequest, Renderer, SettingsResetModal, SliderTarget,
};
use crate::render_library::{FolderPrompt, ManageModal};
use crate::render_stats::StatsClick;
use crate::stats::{
    format_duration_exact, format_duration_quiet, unix_now_secs, BatteryStatus, LocalDateTime,
    StatsLedger, StatsScope, IDLE_AUTO_PAUSE_MS, LOW_BATTERY_PERCENT,
};
use crate::stroke::StrokePoint;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

pub const BUTTON_HOLD_MS: u64 = 260;
pub const BUTTON_DOUBLE_TAP_MS: u64 = 320;
pub const CARD_LONG_PRESS_MS: u64 = 520;
pub const DOC_AUTOSAVE_DEBOUNCE_MS: u64 = 4_000;

#[derive(Debug, Clone, PartialEq, Eq)]
enum CardHoldTarget {
    Puzzle(usize),
    Folder(String),
}

#[derive(Debug, Clone)]
struct CardHoldState {
    target: CardHoldTarget,
    start_x: f32,
    start_y: f32,
    /// Stamped on press if synced, or on the very first `tick(now_ms)` so a stale pre-poll
    /// timestamp can NEVER falsely trigger long-press on a quick tap!
    down_ms: Option<u64>,
    triggered: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhysicalButton {
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Index,
    Puzzle(usize),
    Preferences { return_to_puzzle: Option<usize> },
    Online,
    Folders,
    Statistics { return_to_prefs: Option<Option<usize>> },
}

#[derive(Debug, Clone, Copy, Default)]
struct ButtonTracker {
    down_since_ms: Option<u64>,
    hold_triggered: bool,
    double_tap_triggered: bool,
    pending_tap_at_ms: Option<u64>,
}

/// Platform-independent core application controller.
pub struct SumiApp {
    pub data_dir: PathBuf,
    pub prefs: Preferences,
    pub meta: LibraryMeta,
    pub stats: StatsLedger,
    pub puzzles: Vec<Puzzle>,
    pub docs: Vec<PuzzleDoc>,
    pub screen: Screen,
    pub screen_size: ScreenSize,
    pub prefs_tab: PrefsTab,
    pub stats_scope: StatsScope,
    pub stats_history_page: usize,
    pub local_time: LocalDateTime,
    pub battery: Option<BatteryStatus>,
    /// Platform hardware note shown under the Rotation setting (e.g. tilt-sensor event count).
    pub rotation_note: Option<String>,

    // Local Library filter / sort / manage / folder state
    pub local_query: LocalQuery,
    pub index_page: usize,
    pub local_filters_open: bool,
    pub local_keyboard_open: bool,
    pub manage_mode: bool,
    pub selected_ids: HashSet<String>,
    pub selected_folders: HashSet<String>,
    pub manage_modal: Option<ManageModal>,
    pub folder_prompt: Option<FolderPrompt>,
    folder_prompt_return_index: bool,
    folders_page: usize,
    confirm_delete_folder: Option<String>,
    index_card_hold: Option<CardHoldState>,
    last_now_ms: u64,
    last_input_ms: u64,
    last_wake_activity_ms: u64,
    input_activity_pending: bool,
    timer_last_tick_ms: Option<u64>,
    timer_frac_ms: u64,
    last_rendered_clock_min: Option<i64>,
    last_rendered_timer_min: Option<u64>,
    last_rendered_timer_sec: Option<u64>,
    last_rendered_battery: Option<BatteryStatus>,
    stats_dirty: bool,
    pending_solved_modal: Option<(usize, bool)>,

    // Puzzle & modal state
    pub viewport: Viewport,
    pub menu_open: bool,
    menu_confirm_reset: bool,
    menu_confirm_remove: bool,
    puzzle_modal: Option<ManageModal>,
    confirm_clear_history: bool,
    settings_reset_modal: Option<SettingsResetModal>,
    pub pref_keypad: Option<PrefKeypad>,
    active_slider: Option<(SliderTarget, i32, i32)>,

    // Frontlight & platform requests
    pub frontlight: FrontlightState,
    frontlight_dirty: bool,
    pub frontlight_modal_open: bool,
    frontlight_hits: Vec<HitRegion<LightModalClick>>,
    active_light_slider: Option<(LightSliderTarget, i32, i32)>,
    sleep_requested: bool,
    wifi_retry_requested: bool,
    last_online_failed: bool,
    low_battery_flushed: bool,

    // Native multi-source catalog browser state (WebPBN / Hanjie-Star / Nonogram-DB)
    pub browse_query: BrowseQuery,
    pub browse_entries: Vec<CatalogEntry>,
    pub browse_total_pages: Option<u32>,
    pub browse_has_next: bool,
    pub browse_loaded_once: bool,
    pub browse_filters_open: bool,
    pub browse_keyboard_open: bool,
    pub keyboard_layer: KeyboardLayer,

    active_gesture: Option<ActiveGesture>,
    pub(crate) hover_page: Option<(f32, f32)>,
    live_span_count: Option<usize>,
    check_message: Option<String>,

    online_rx: Option<Receiver<OnlineEvent>>,
    online_status: Option<String>,
    pending_history_redownload: Option<DirectImport>,

    top_btn: ButtonTracker,
    bottom_btn: ButtonTracker,

    index_hits: Vec<HitRegion<IndexClick>>,
    puzzle_modal_hits: Vec<HitRegion<IndexClick>>,
    menu_hits: Vec<HitRegion<MenuAction>>,
    pref_hits: Vec<HitRegion<PrefClick>>,
    online_hits: Vec<HitRegion<OnlineClick>>,
    folders_hits: Vec<HitRegion<FoldersClick>>,
    stats_hits: Vec<HitRegion<StatsClick>>,

    dirty: Option<RefreshRequest>,
    needs_recomposite: bool,
    needs_chrome_refresh: bool,
    needs_hover_refresh: bool,
    needs_frontlight_only: bool,
    needs_text_input_only: bool,
    doc_dirty_since_ms: Option<(usize, u64)>,
    rendered_hover_cell: Option<(usize, usize)>,
    moves_since_full_clean: u32,
    pub exit_requested: bool,
}

impl SumiApp {
    pub fn new(data_dir: PathBuf) -> Self {
        let prefs_path = data_dir.join("preferences.json");
        let prefs = Preferences::load_or_default(&prefs_path);

        let meta_path = data_dir.join("library_meta.json");
        let mut meta = LibraryMeta::load_or_default(&meta_path);
        meta.sync_disk_folders(&data_dir);

        let stats_path = data_dir.join("stats.json");
        let stats = StatsLedger::load_or_default(&stats_path);

        let (mut puzzles, docs) = load_all_puzzles_and_docs(&data_dir, &mut meta, prefs.design_style);
        // Place built-in starter folio puzzles into their own "Starter Folio" folder on first run
        meta.ensure_starter_folder(&puzzles);
        meta.save(&meta_path);

        // Optional auto-resume straight into last puzzle sheet
        let initial_screen = if prefs.resume_last_puzzle {
            meta.last_opened_id
                .as_ref()
                .and_then(|id| puzzles.iter().position(|p| &p.id == id))
                .map(Screen::Puzzle)
                .unwrap_or(Screen::Index)
        } else {
            Screen::Index
        };
        if let Screen::Puzzle(idx) = initial_screen {
            puzzles[idx].ensure_solution_computed();
        }

        let initial_puzzle_modal = match initial_screen {
            Screen::Puzzle(idx) if docs.get(idx).map(|d| d.solved).unwrap_or(false) => {
                Some(ManageModal::PuzzleSolved {
                    idx,
                    new_best: false,
                })
            }
            _ => None,
        };

        let screen_size = ScreenSize::PORTRAIT;

        Self {
            data_dir,
            prefs,
            meta,
            stats,
            puzzles,
            docs,
            screen: initial_screen,
            screen_size,
            prefs_tab: PrefsTab::Pen,
            stats_scope: StatsScope::AllTime,
            stats_history_page: 0,
            local_time: LocalDateTime::now(),
            battery: None,
            local_query: LocalQuery::default(),
            index_page: 0,
            local_filters_open: false,
            local_keyboard_open: false,
            manage_mode: false,
            selected_ids: HashSet::new(),
            selected_folders: HashSet::new(),
            manage_modal: None,
            folder_prompt: None,
            folder_prompt_return_index: false,
            folders_page: 0,
            confirm_delete_folder: None,
            index_card_hold: None,
            last_now_ms: 0,
            last_input_ms: 0,
            last_wake_activity_ms: 0,
            input_activity_pending: true,
            timer_last_tick_ms: None,
            timer_frac_ms: 0,
            last_rendered_clock_min: None,
            last_rendered_timer_min: None,
            last_rendered_timer_sec: None,
            rotation_note: None,
            last_rendered_battery: None,
            stats_dirty: false,
            pending_solved_modal: None,
            viewport: Viewport::default(),
            menu_open: false,
            menu_confirm_reset: false,
            menu_confirm_remove: false,
            puzzle_modal: initial_puzzle_modal,
            confirm_clear_history: false,
            settings_reset_modal: None,
            pref_keypad: None,
            active_slider: None,
            frontlight: FrontlightState::default(),
            frontlight_dirty: false,
            frontlight_modal_open: false,
            frontlight_hits: Vec::new(),
            active_light_slider: None,
            sleep_requested: false,
            wifi_retry_requested: false,
            last_online_failed: false,
            low_battery_flushed: false,
            browse_query: BrowseQuery::default(),
            browse_entries: Vec::new(),
            browse_total_pages: None,
            browse_has_next: false,
            browse_loaded_once: false,
            browse_filters_open: false,
            browse_keyboard_open: false,
            keyboard_layer: KeyboardLayer::Lower,
            active_gesture: None,
            hover_page: None,
            live_span_count: None,
            check_message: None,
            online_rx: None,
            online_status: None,
            pending_history_redownload: None,
            top_btn: ButtonTracker::default(),
            bottom_btn: ButtonTracker::default(),
            index_hits: Vec::new(),
            puzzle_modal_hits: Vec::new(),
            menu_hits: Vec::new(),
            pref_hits: Vec::new(),
            online_hits: Vec::new(),
            folders_hits: Vec::new(),
            stats_hits: Vec::new(),
            dirty: Some(RefreshRequest::new(
                screen_size.full_rect(),
                RefreshKind::FullClean,
            )),
            needs_recomposite: true,
            needs_chrome_refresh: false,
            needs_hover_refresh: false,
            needs_frontlight_only: false,
            needs_text_input_only: false,
            doc_dirty_since_ms: None,
            rendered_hover_cell: None,
            moves_since_full_clean: 0,
            exit_requested: false,
        }
    }

    /// Updates the active viewport size (`1264 × 1680` Portrait or `1680 × 1264` Landscape),
    /// resizes the renderer in-place (zero reallocation!), resets zoom, and requests `FullClean`.
    pub fn set_screen_size(&mut self, size: ScreenSize, renderer: &mut Renderer) {
        let changed = self.screen_size != size || renderer.screen_size() != size;
        self.screen_size = size;
        renderer.resize(size);
        if changed {
            self.active_slider = None;
            self.active_light_slider = None;
            self.index_card_hold = None;
            self.viewport.reset();
            self.hover_page = None;
            self.clamp_index_page();
            self.clamp_folders_page();
            self.mark_full_refresh(RefreshKind::FullClean);
        }
    }

    /// Called whenever the hardware framebuffer changes orientation (both 90° Portrait↔Landscape
    /// AND 180° UR↔UD / CW↔CCW flips!). Always schedules a `FullClean` repaint even when pixel
    /// dimensions stay identical so 180° flips immediately redraw into the newly rotated buffer,
    /// while preserving puzzle zoom on 180° flips.
    pub fn on_orientation_changed(&mut self, size: ScreenSize, renderer: &mut Renderer) {
        self.set_screen_size(size, renderer);
        self.active_slider = None;
        self.active_light_slider = None;
        self.index_card_hold = None;
        self.hover_page = None;
        self.mark_full_refresh(RefreshKind::FullClean);
    }

    /// True while a stylus stroke or slider drag is in progress (hardware rotation defers until lift).
    pub fn is_stroke_or_slider_active(&self) -> bool {
        self.active_gesture.is_some()
            || self.active_slider.is_some()
            || self.active_light_slider.is_some()
    }

    /// True while any modal, menu, filter drawer, prompt, or on-screen keyboard overlay is open.
    pub fn is_modal_or_menu_open(&self) -> bool {
        self.frontlight_modal_open
            || self.menu_open
            || self.manage_modal.is_some()
            || self.puzzle_modal.is_some()
            || self.settings_reset_modal.is_some()
            || self.pref_keypad.is_some()
            || self.local_filters_open
            || self.browse_filters_open
            || self.local_keyboard_open
            || self.browse_keyboard_open
            || self.folder_prompt.is_some()
    }

    /// Syncs hardware frontlight brightness/warmth into UI state without marking dirty.
    pub fn set_frontlight_state(&mut self, state: FrontlightState) {
        if self.frontlight != state {
            self.frontlight = state;
            if self.frontlight_modal_open {
                self.mark_frontlight_only_refresh();
            }
        }
    }

    /// Adjusts frontlight brightness by `delta` (clamped `0..=100`) and queues a hardware sync.
    pub fn adjust_frontlight_brightness(&mut self, delta: i32) -> bool {
        let next = (self.frontlight.brightness as i32 + delta).clamp(0, 100) as u8;
        if self.frontlight.brightness != next {
            self.frontlight.brightness = next;
            self.frontlight_dirty = true;
            if self.frontlight_modal_open {
                self.mark_frontlight_only_refresh();
            }
            true
        } else {
            false
        }
    }

    /// Returns updated frontlight brightness/warmth when changed via UI controls or edge swipe.
    pub fn take_frontlight_update(&mut self) -> Option<FrontlightState> {
        if self.frontlight_dirty {
            self.frontlight_dirty = false;
            Some(self.frontlight)
        } else {
            None
        }
    }

    /// Returns `true` once when the user tapped `Sleep Now` inside the Frontlight modal.
    pub fn take_sleep_request(&mut self) -> bool {
        std::mem::take(&mut self.sleep_requested)
    }

    /// Returns `true` once when Browse Online wants the platform to retry Wi-Fi connection.
    pub fn take_wifi_retry_request(&mut self) -> bool {
        std::mem::take(&mut self.wifi_retry_requested)
    }

    /// Returns `true` when the active screen needs Wi-Fi radio power (Browse Online or History redownload).
    pub fn needs_wifi(&self) -> bool {
        matches!(self.screen, Screen::Online)
            || (matches!(self.screen, Screen::Statistics { .. })
                && (self.online_rx.is_some() || self.pending_history_redownload.is_some()))
    }

    /// Cancels an in-flight online search while Wi-Fi reconnects asynchronously.
    pub fn cancel_online_request_for_wifi(&mut self, msg: &str) {
        self.online_rx = None;
        self.online_status = Some(msg.to_string());
        if matches!(self.screen, Screen::Online | Screen::Statistics { .. }) {
            self.mark_full_refresh(RefreshKind::CleanPartial);
        }
    }

    /// Resumes a pending online search or Solved History redownload once async Wi-Fi finishes connecting.
    pub fn on_wifi_ready(&mut self, connected: bool) {
        match self.screen {
            Screen::Online => {
                if connected {
                    self.trigger_catalog_search();
                } else {
                    self.set_online_status_message("Wi-Fi unavailable — connect in Kobo Settings first");
                }
            }
            Screen::Statistics { .. } => {
                if connected {
                    if let Some(target) = self.pending_history_redownload.clone() {
                        let next_num = self.puzzles.len() as u32 + 1;
                        self.online_status = Some("Redownloading from history...".into());
                        self.online_rx = Some(spawn_fetch_direct(
                            target,
                            self.data_dir.clone(),
                            next_num,
                            false,
                            false,
                        ));
                        self.mark_full_refresh(RefreshKind::CleanPartial);
                    }
                } else {
                    self.pending_history_redownload = None;
                    self.online_status =
                        Some("Wi-Fi unavailable — connect in Kobo Settings first".into());
                    self.mark_full_refresh(RefreshKind::CleanPartial);
                }
            }
            _ => {}
        }
    }

    /// Resets sheets, downloaded puzzles, custom folders, and preferences back to a fresh install.
    /// Statistics and solved history are preserved unless `wipe_history` is explicitly checked.
    pub fn factory_reset(&mut self, wipe_history: bool) {
        self.active_gesture = None;
        self.online_rx = None;
        self.online_status = None;
        self.pending_history_redownload = None;
        self.doc_dirty_since_ms = None;
        self.pending_solved_modal = None;
        self.menu_open = false;
        self.menu_confirm_reset = false;
        self.menu_confirm_remove = false;
        self.puzzle_modal = None;
        self.manage_modal = None;
        self.manage_mode = false;
        self.selected_ids.clear();
        self.selected_folders.clear();
        self.folder_prompt = None;
        self.folder_prompt_return_index = false;
        self.confirm_delete_folder = None;
        self.confirm_clear_history = false;
        self.settings_reset_modal = None;
        self.pref_keypad = None;
        self.active_slider = None;
        self.local_filters_open = false;
        self.local_keyboard_open = false;
        self.browse_filters_open = false;
        self.browse_keyboard_open = false;
        self.browse_entries.clear();
        self.browse_loaded_once = false;
        self.viewport.reset();

        // Wipe local sheets and downloaded/sideloaded library directories cleanly.
        for sub in ["sheets", "library"] {
            let dir = self.data_dir.join(sub);
            if dir.exists() {
                let _ = std::fs::remove_dir_all(&dir);
            }
            let _ = std::fs::create_dir_all(&dir);
        }

        // Reset preferences to defaults.
        self.prefs.reset_to_defaults();
        self.save_prefs();

        // Preserve permanent solved history unless explicitly requested to wipe.
        let preserved_solved = if wipe_history {
            HashSet::new()
        } else {
            self.meta.solved_ids.clone()
        };
        self.meta = LibraryMeta::default();
        self.meta.solved_ids = preserved_solved;

        if wipe_history {
            self.stats.clear();
            self.save_stats();
            self.stats_dirty = false;
        }

        let (puzzles, docs) =
            load_all_puzzles_and_docs(&self.data_dir, &mut self.meta, self.prefs.design_style);
        self.puzzles = puzzles;
        self.docs = docs;
        self.meta.ensure_starter_folder(&self.puzzles);
        self.save_meta();

        self.local_query = LocalQuery::default();
        self.index_page = 0;
        self.stats_history_page = 0;
        self.screen = Screen::Index;
        self.mark_full_refresh(RefreshKind::FullClean);
    }

    /// Syncs the monotonic millisecond clock BEFORE dispatching a batch of hardware input events
    /// so long-press thresholds and activity timestamps never compare against a stale pre-poll time!
    pub fn sync_clock_ms(&mut self, now_ms: u64) {
        self.last_now_ms = now_ms;
    }

    /// Injects current local wall-clock date & time (called from Kobo C `localtime_r` shim or tests).
    pub fn set_local_time(&mut self, dt: LocalDateTime) {
        self.local_time = dt;
    }

    /// Injects hardware battery telemetry (read quietly at most 1×/min on Kobo).
    /// When battery drops to or below 10% while discharging, forces the battery badge visible
    /// in alert color and performs a one-shot durable flush of active progress.
    pub fn set_battery_status(&mut self, bat: Option<BatteryStatus>) {
        let prev_visible = self.visible_battery();
        if self.battery != bat {
            self.battery = bat;
            if let Some(b) = bat {
                if b.is_low() {
                    if !self.low_battery_flushed {
                        self.low_battery_flushed = true;
                        self.flush_all_state();
                    }
                } else if b.charging || b.percent > LOW_BATTERY_PERCENT + 5 {
                    self.low_battery_flushed = false;
                }
            }
            let next_visible = self.visible_battery();
            if prev_visible != next_visible && !self.frontlight_modal_open {
                match self.screen {
                    Screen::Index => {
                        let strip = PixelRect::new(0, 0, self.screen_size.w as i32, 82);
                        self.mark_partial_refresh(strip, RefreshKind::CleanPartial);
                    }
                    Screen::Puzzle(idx) if !self.menu_open && self.puzzle_modal.is_none() => {
                        let layout = PuzzleLayout::compute_for(
                            &self.puzzles[idx],
                            self.prefs.design_style,
                            self.screen_size,
                        );
                        let strip = self.puzzle_chrome_refresh_rect(&layout, false);
                        self.mark_chrome_only_refresh(strip, RefreshKind::CleanPartial);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Sets a quiet status banner inside Browse Online (e.g., `"Connecting to Wi-Fi..."`).
    pub fn set_online_status_message(&mut self, msg: &str) {
        if msg.contains("Wi-Fi unavailable") {
            self.last_online_failed = true;
        }
        self.online_status = Some(msg.to_string());
        if matches!(self.screen, Screen::Online) {
            self.mark_full_refresh(RefreshKind::CleanPartial);
        }
    }

    pub fn visible_battery(&self) -> Option<BatteryStatus> {
        let bat = self.battery?;
        if self.prefs.show_battery || bat.is_low() {
            Some(bat)
        } else {
            None
        }
    }

    fn note_user_activity(&mut self) {
        self.last_input_ms = self.last_now_ms;
        self.last_wake_activity_ms = self.last_now_ms;
        self.input_activity_pending = true;
    }

    /// Marks physical user presence (hover, canvas finger touch, rotation, button release, wake)
    /// so Auto-Sleep never fires while actively looking at or handling the device, without
    /// artificially keeping the 90-second solve timer ticking when not marking cells.
    pub fn note_wake_activity(&mut self, now_ms: u64) {
        self.last_wake_activity_ms = now_ms;
    }

    /// Stamps an exact startup or post-wake timestamp so idle timers measure accurately from `now_ms`.
    pub fn reset_idle_at(&mut self, now_ms: u64) {
        self.last_now_ms = now_ms;
        self.last_input_ms = now_ms;
        self.last_wake_activity_ms = now_ms;
        self.input_activity_pending = false;
    }

    /// Elapsed seconds since the last physical activity used for Auto-Sleep.
    pub fn idle_wake_secs(&self, now_ms: u64) -> u64 {
        if self.input_activity_pending {
            0
        } else {
            now_ms.saturating_sub(self.last_wake_activity_ms) / 1000
        }
    }

    pub fn save_stats(&mut self) {
        self.stats.save_durable(&self.data_dir.join("stats.json"));
        self.stats_dirty = false;
    }

    /// Saves all state safely and durably before suspend or exit.
    pub fn flush_all_state(&mut self) {
        let pending_idx = self.doc_dirty_since_ms.take().map(|(i, _)| i);
        if let Some(idx) = pending_idx {
            if idx < self.puzzles.len() {
                self.save_doc_durable(idx);
            }
        }
        if let Screen::Puzzle(idx) = self.screen {
            if idx < self.puzzles.len() && pending_idx != Some(idx) {
                self.save_doc_durable(idx);
            }
        }
        self.save_prefs();
        self.save_meta();
        if self.stats_dirty {
            self.save_stats();
        }
    }

    /// Renders the configured E-Ink Sleep Screen right before hardware suspend.
    pub fn render_sleep_screen(&mut self, renderer: &mut Renderer) {
        if self.active_gesture.is_some() {
            self.on_pen_up();
        }
        self.active_slider = None;
        self.active_light_slider = None;
        self.index_card_hold = None;
        self.online_rx = None;
        self.timer_last_tick_ms = None;
        self.flush_all_state();
        let had_overlay = self.menu_open
            || self.puzzle_modal.is_some()
            || self.frontlight_modal_open
            || self.settings_reset_modal.is_some();
        let needs_redraw = had_overlay || self.needs_recomposite;
        if had_overlay {
            self.menu_open = false;
            self.menu_confirm_reset = false;
            self.menu_confirm_remove = false;
            self.puzzle_modal = None;
            self.frontlight_modal_open = false;
            self.settings_reset_modal = None;
        }
        if self.prefs.sleep_screen == SleepScreen::CurrentPuzzle && needs_redraw {
            self.mark_full_refresh(RefreshKind::FullClean);
            let _ = self.render_if_needed(renderer);
        }
        let active_idx = match self.screen {
            Screen::Puzzle(idx) if idx < self.puzzles.len() => Some(idx),
            _ => None,
        };
        renderer.render_sleep_overlay(&self.puzzles, &self.docs, active_idx, &self.prefs);
    }

    /// Marks the full screen dirty on wake from sleep to restore the active screen cleanly.
    pub fn wake_from_sleep(&mut self) {
        self.timer_last_tick_ms = None;
        self.active_gesture = None;
        self.active_slider = None;
        self.active_light_slider = None;
        self.index_card_hold = None;
        self.live_span_count = None;
        self.top_btn = ButtonTracker::default();
        self.bottom_btn = ButtonTracker::default();
        self.last_input_ms = self.last_now_ms;
        self.last_wake_activity_ms = self.last_now_ms;
        self.input_activity_pending = true;
        self.mark_full_refresh(RefreshKind::FullClean);
    }

    /// True while a background online request, button timer, or Home card long-press is active,
    /// telling the Kobo event loop to use a short poll timeout instead of sleeping indefinitely.
    pub fn needs_fast_poll(&self) -> bool {
        self.online_rx.is_some()
            || (self.top_btn.down_since_ms.is_some() && !self.top_btn.hold_triggered)
            || (self.bottom_btn.down_since_ms.is_some() && !self.bottom_btn.hold_triggered)
            || self.top_btn.pending_tap_at_ms.is_some()
            || self.bottom_btn.pending_tap_at_ms.is_some()
            || self.index_card_hold.as_ref().is_some_and(|h| !h.triggered)
    }

    /// Updates the platform hardware rotation status note shown in Settings -> Buttons.
    pub fn set_rotation_note(&mut self, note: Option<String>) {
        if self.rotation_note != note {
            self.rotation_note = note;
            if matches!(self.screen, Screen::Preferences { .. })
                && self.prefs_tab == PrefsTab::Buttons
            {
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
        }
    }

    /// True once the user has been idle longer than `prefs.auto_sleep` (and no stroke/fetch is active).
    pub fn should_auto_sleep(&self, now_ms: u64) -> bool {
        let Some(limit_ms) = self.prefs.auto_sleep.idle_ms() else {
            return false;
        };
        if self.input_activity_pending
            || self.is_stroke_or_slider_active()
            || self.needs_fast_poll()
        {
            return false;
        }
        now_ms.saturating_sub(self.last_wake_activity_ms) >= limit_ms
    }

    /// Optimal `poll()` timeout in ms for zero-CPU E-Ink battery life while keeping the timer, clock & auto-sleep exact.
    pub fn next_poll_timeout_ms(&self, now_ms: u64) -> i32 {
        if self.needs_fast_poll() {
            return 30;
        }
        let mut wait_ms: Option<i32> = None;
        if let Screen::Puzzle(idx) = self.screen {
            if !self.menu_open && self.puzzle_modal.is_none() && !self.frontlight_modal_open {
                let actively_solving = !self.docs[idx].solved
                    && (self.input_activity_pending
                        || now_ms.saturating_sub(self.last_input_ms) < IDLE_AUTO_PAUSE_MS);
                if actively_solving && self.prefs.timer_mode == TimerMode::LiveSeconds {
                    // Align poll timeout cleanly to the next integer-second boundary so the live
                    // timer ticks on a steady 1.000 s cadence with zero jitter or skipped seconds.
                    let pending_ms = self
                        .timer_last_tick_ms
                        .map_or(0, |prev| now_ms.saturating_sub(prev));
                    let into_sec = (self.timer_frac_ms + pending_ms) % 1000;
                    return (1000 - into_sec).clamp(50, 1000) as i32;
                }
                if actively_solving && self.prefs.timer_mode != TimerMode::Off {
                    let secs_to_next_min = (60 - (self.docs[idx].elapsed_secs % 60) as i32).clamp(1, 60);
                    wait_ms = Some(secs_to_next_min * 1000);
                }
                if self.prefs.clock_mode != ClockMode::Off {
                    let secs_left = (60 - self.local_time.second as i32).clamp(1, 60);
                    let ms = secs_left * 1000;
                    wait_ms = Some(wait_ms.map_or(ms, |w| w.min(ms)));
                }
            }
        }
        if let Some((_, t0)) = self.doc_dirty_since_ms {
            let rem = DOC_AUTOSAVE_DEBOUNCE_MS
                .saturating_sub(now_ms.saturating_sub(t0))
                .clamp(250, DOC_AUTOSAVE_DEBOUNCE_MS) as i32;
            wait_ms = Some(wait_ms.map_or(rem, |w| w.min(rem)));
        }
        if let Some(limit_ms) = self.prefs.auto_sleep.idle_ms() {
            let elapsed = if self.input_activity_pending {
                0
            } else {
                now_ms.saturating_sub(self.last_wake_activity_ms)
            };
            let rem = limit_ms
                .saturating_sub(elapsed)
                .clamp(1_000, i32::MAX as u64) as i32;
            wait_ms = Some(wait_ms.map_or(rem, |w| w.min(rem)));
        }
        wait_ms.unwrap_or(-1)
    }

    /// True when screen point `(sx, sy)` lies on the live puzzle drawing canvas (not chrome/menu/modal),
    /// so capacitive fingers should pan/pinch instead of firing stylus clicks.
    pub fn is_puzzle_canvas_point(&self, sx: f32, sy: f32) -> bool {
        let Screen::Puzzle(idx) = self.screen else {
            return false;
        };
        if self.menu_open
            || self.puzzle_modal.is_some()
            || self.frontlight_modal_open
            || self.check_message.is_some()
        {
            return false;
        }
        let Some(pz) = self.puzzles.get(idx) else {
            return false;
        };
        let layout = PuzzleLayout::compute_for(pz, self.prefs.design_style, self.screen_size);
        if layout.menu_hit_rect.contains(sx, sy) || layout.back_hit_rect.contains(sx, sy) {
            return false;
        }
        layout.body_clip().contains(sx, sy)
    }

    pub fn is_accepting_text(&self) -> bool {
        self.screen == Screen::Online
            || (self.screen == Screen::Index && self.local_filters_open)
            || (self.screen == Screen::Folders && self.folder_prompt.is_some())
            || (matches!(self.screen, Screen::Preferences { .. }) && self.pref_keypad.is_some())
    }

    pub fn current_puzzle_index(&self) -> Option<usize> {
        match self.screen {
            Screen::Puzzle(idx) => Some(idx),
            _ => None,
        }
    }

    pub fn is_puzzle_solved_modal_open(&self, idx: usize) -> bool {
        matches!(self.puzzle_modal, Some(ManageModal::PuzzleSolved { idx: i, .. }) if i == idx)
    }

    pub fn current_layout(&self) -> Option<PuzzleLayout> {
        let idx = self.current_puzzle_index()?;
        Some(PuzzleLayout::compute_for(
            &self.puzzles[idx],
            self.prefs.design_style,
            self.screen_size,
        ))
    }

    fn format_puzzle_clock_timer(&self, idx: usize) -> Option<String> {
        let mut parts = Vec::with_capacity(2);
        let secs = self.docs[idx].elapsed_secs;
        match self.prefs.timer_mode {
            TimerMode::Off => {}
            TimerMode::QuietMinutes => {
                if self.docs[idx].solved && secs > 0 {
                    parts.push(format_duration_exact(secs));
                } else {
                    parts.push(format_duration_quiet(secs));
                }
            }
            TimerMode::LiveSeconds => {
                parts.push(format_duration_exact(secs));
            }
        }
        if let Some(clk) = self.local_time.format_clock(self.prefs.clock_mode) {
            parts.push(clk);
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("  ·  "))
        }
    }

    fn puzzle_chrome_refresh_rect(&self, layout: &PuzzleLayout, timer_only: bool) -> PixelRect {
        let sw = self.screen_size.w as i32;
        let sh = self.screen_size.h as i32;
        match layout.style {
            DesignStyle::Instrument => {
                // Wide enough to cover `RAW PENCIL TRIAL 200%` + `1:00:00 · 12:34 PM` + battery
                // even when width transitions (e.g. `59:59` -> `1:00:00`) shift pills left.
                let x0 = if timer_only {
                    (sw - 720).max(388)
                } else {
                    204
                };
                PixelRect::new(x0, 0, sw - 186, layout.header_h - 2).clamp_to(self.screen_size)
            }
            DesignStyle::Paperback | DesignStyle::Pocket => {
                if timer_only {
                    // Centered folio strip wide enough for pills + H:MM:SS + 12h clock
                    PixelRect::new(
                        (sw / 2 - 360).max(216),
                        sh - layout.footer_h + 2,
                        (sw / 2 + 360).min(sw - 120),
                        sh,
                    )
                    .clamp_to(self.screen_size)
                } else {
                    // Covers centered folio strip + battery indicator left of Menu
                    PixelRect::new(216, sh - layout.footer_h + 2, sw - 120, sh)
                        .clamp_to(self.screen_size)
                }
            }
        }
    }

    pub fn set_design_style(&mut self, style: DesignStyle) {
        if self.prefs.design_style != style {
            self.prefs.design_style = style;
            self.viewport.reset();
            self.clamp_index_page();
            self.save_prefs();
            self.mark_full_refresh(RefreshKind::FullClean);
        }
    }

    pub fn set_color_theme(&mut self, theme: ColorTheme) {
        if self.prefs.color_theme != theme {
            self.prefs.color_theme = theme;
            self.save_prefs();
            self.mark_full_refresh(RefreshKind::FullClean);
        }
    }

    pub fn cycle_color_theme(&mut self) {
        let next = self.prefs.color_theme.next();
        self.set_color_theme(next);
    }

    pub fn is_hold_action_active(&self, target: ButtonHoldAction) -> bool {
        (self.top_btn.hold_triggered && self.prefs.top_button_hold == target)
            || (self.bottom_btn.hold_triggered && self.prefs.bottom_button_hold == target)
    }

    pub fn save_prefs(&self) {
        let _ = self.prefs.save(&self.data_dir.join("preferences.json"));
    }

    pub fn save_meta(&self) {
        self.meta.save(&self.data_dir.join("library_meta.json"));
    }

    pub fn save_doc(&self, idx: usize) {
        let p = &self.puzzles[idx];
        let path = self.data_dir.join("sheets").join(format!("{}.json", p.id));
        let _ = self.docs[idx].save(&path);
    }

    pub fn save_doc_durable(&self, idx: usize) {
        let p = &self.puzzles[idx];
        let path = self.data_dir.join("sheets").join(format!("{}.json", p.id));
        let _ = self.docs[idx].save_durable(&path);
    }

    fn mark_doc_dirty(&mut self, idx: usize) {
        self.doc_dirty_since_ms = Some((idx, self.last_now_ms));
    }

    fn flush_pending_doc(&mut self, durable: bool) {
        if let Some((idx, _)) = self.doc_dirty_since_ms.take() {
            if idx < self.puzzles.len() {
                if durable {
                    self.save_doc_durable(idx);
                } else {
                    self.save_doc(idx);
                }
            }
        }
    }

    fn update_solved_state(&mut self, idx: usize) {
        let already_recorded = self.docs[idx].solved_recorded;
        let solved = self.puzzles[idx].is_grid_solved(&self.docs[idx].cells);
        self.docs[idx].solved = solved;
        if solved {
            let id = self.puzzles[idx].id.clone();
            if !self.meta.is_solved(&id) {
                self.meta.mark_solved(&id);
                self.save_meta();
            }
            if !already_recorded {
                self.docs[idx].solved_recorded = true;
                // If solved while in red-pencil Trial mode, promote the winning trial cleanly
                // to crisp solid black ink so the finished artwork and Solved card are pure ink!
                if self.docs[idx].has_trial_content() {
                    self.docs[idx].commit_trial();
                }
                let date_key = self.local_time.date_key();
                let outcome = self.stats.record_solve(
                    &self.puzzles[idx],
                    &self.docs[idx],
                    unix_now_secs(),
                    &date_key,
                );
                self.save_stats();
                if self.active_gesture.is_some() {
                    // Wait until pen lifts before presenting the Solved celebration card!
                    self.pending_solved_modal = Some((idx, outcome.new_best));
                } else {
                    self.doc_dirty_since_ms = None;
                    self.save_doc_durable(idx);
                    self.puzzle_modal = Some(ManageModal::PuzzleSolved {
                        idx,
                        new_best: outcome.new_best,
                    });
                    self.mark_full_refresh(RefreshKind::FullClean);
                }
            }
        }
    }

    fn index_per_page(&self) -> usize {
        if self.screen_size.is_landscape() {
            8
        } else {
            match self.prefs.design_style {
                DesignStyle::Instrument => 8,
                DesignStyle::Paperback | DesignStyle::Pocket => 9,
            }
        }
    }

    fn total_index_pages(&self) -> usize {
        let n = build_library_items(&self.puzzles, &self.docs, &self.meta, &self.local_query).len();
        n.max(1).div_ceil(self.index_per_page())
    }

    fn clamp_index_page(&mut self) {
        let total = self.total_index_pages();
        if self.index_page >= total {
            self.index_page = total.saturating_sub(1);
        }
    }

    fn clamp_folders_page(&mut self) {
        let per_page = if self.screen_size.is_landscape() { 11 } else { 12 };
        let total = self.meta.folders.len().max(1).div_ceil(per_page);
        if self.folders_page >= total {
            self.folders_page = total.saturating_sub(1);
        }
    }

    fn mark_full_refresh(&mut self, kind: RefreshKind) {
        self.needs_recomposite = true;
        // CRITICAL: Never downgrade a queued higher-priority refresh (e.g. FullClean from open_puzzle
        // or PinchEnd must NEVER be overwritten by a subsequent PenHover or Pan FastMono!).
        let merged = match self.dirty {
            Some(prev) => max_refresh(prev.kind, kind),
            None => kind,
        };
        if merged == RefreshKind::FullClean {
            self.moves_since_full_clean = 0;
        }
        self.dirty = Some(RefreshRequest::new(self.screen_size.full_rect(), merged));
    }

    /// Schedules a recomposite refreshing only the affected screen rectangle (faster & lower power on E-Ink!),
    /// automatically expanding to full-page whenever merged with a `FullClean` request.
    fn mark_partial_refresh(&mut self, rect: PixelRect, kind: RefreshKind) {
        self.mark_partial_refresh_pair(rect, None, kind);
    }

    fn mark_partial_refresh_pair(
        &mut self,
        rect: PixelRect,
        extra: Option<PixelRect>,
        kind: RefreshKind,
    ) {
        self.needs_recomposite = true;
        let clamped = rect.clamp_to(self.screen_size);
        let extra_clamped = extra
            .map(|r| r.clamp_to(self.screen_size))
            .filter(|r| !r.is_empty());
        let incoming = if clamped.is_empty() && extra_clamped.is_none() {
            RefreshRequest::new(self.screen_size.full_rect(), kind)
        } else {
            RefreshRequest::with_extra(clamped, extra_clamped, kind)
        };
        let merged = match self.dirty {
            Some(prev) => prev.merge(incoming, self.screen_size),
            None => incoming,
        };
        if merged.kind == RefreshKind::FullClean {
            self.moves_since_full_clean = 0;
        }
        self.dirty = Some(merged);
    }

    /// Schedules an in-place hover tick update without re-rasterizing the grid.
    fn mark_hover_only_refresh(&mut self, rect: PixelRect, extra: Option<PixelRect>) {
        self.needs_hover_refresh = true;
        let incoming = RefreshRequest::with_extra(
            rect.clamp_to(self.screen_size),
            extra.map(|r| r.clamp_to(self.screen_size)),
            RefreshKind::FastMono,
        );
        self.dirty = Some(match self.dirty {
            Some(prev) => prev.merge(incoming, self.screen_size),
            None => incoming,
        });
    }

    /// Schedules a targeted repaint of only the centered Frontlight modal box (`720 × 450`)
    /// without re-rasterizing the underlying puzzle grid or library thumbnails.
    fn mark_frontlight_only_refresh(&mut self) {
        let rect = Renderer::frontlight_modal_rect(self.screen_size, self.frontlight.has_warmth)
            .expand(4)
            .clamp_to(self.screen_size);
        self.needs_frontlight_only = true;
        let incoming = RefreshRequest::new(rect, RefreshKind::CleanPartial);
        self.dirty = Some(match self.dirty {
            Some(prev) => prev.merge(incoming, self.screen_size),
            None => incoming,
        });
    }

    /// Schedules a chrome-only partial refresh for live timer ticks,
    /// wall-clock updates, and battery updates without re-rasterizing the 6.37 MB puzzle grid.
    fn mark_chrome_only_refresh(&mut self, rect: PixelRect, kind: RefreshKind) {
        self.needs_chrome_refresh = true;
        let incoming = RefreshRequest::new(rect.clamp_to(self.screen_size), kind);
        self.dirty = Some(match self.dirty {
            Some(prev) => prev.merge(incoming, self.screen_size),
            None => incoming,
        });
    }

    /// Schedules an in-place repaint of only the active text input box (Browse Online search bar
    /// or Folders rename/create field) without re-rasterizing the 5-row keyboard or background cards.
    fn mark_text_input_only_refresh(&mut self, rect: PixelRect) {
        self.needs_text_input_only = true;
        let incoming = RefreshRequest::new(rect.clamp_to(self.screen_size), RefreshKind::FastMono);
        self.dirty = Some(match self.dirty {
            Some(prev) => prev.merge(incoming, self.screen_size),
            None => incoming,
        });
    }

    fn online_search_bar_rect(&self) -> PixelRect {
        let sw = self.screen_size.w as i32;
        let landscape = self.screen_size.is_landscape();
        let hdr_h = if landscape { 70 } else { 76 };
        let src_h = if landscape { 46 } else { 50 };
        let sb_y = hdr_h + 8 + src_h + 10;
        let sb_h = if landscape { 50 } else { 54 };
        PixelRect::new(0, sb_y - 4, sw, sb_y + sb_h + 4).clamp_to(self.screen_size)
    }

    fn folder_prompt_input_rect(&self) -> PixelRect {
        let sw = self.screen_size.w as i32;
        let kb_top = self.keyboard_refresh_rect().y0;
        let box_y = kb_top - 144;
        PixelRect::from_xywh(32, box_y + 56, sw - 352, 64).clamp_to(self.screen_size)
    }

    fn gesture_dirty_screen_rects(
        &self,
        puzzle: &Puzzle,
        layout: &PuzzleLayout,
        upd: &GestureUpdate,
        chrome_dirty: bool,
    ) -> (PixelRect, Option<PixelRect>) {
        let Some(b) = upd.dirty_bounds else {
            return (self.screen_size.full_rect(), None);
        };
        let (x0, y0) = self.viewport.page_to_screen(b.min_x, b.min_y, layout.header_h);
        let (x1, y1) = self.viewport.page_to_screen(b.max_x, b.max_y, layout.header_h);
        let r = PixelRect::new(
            x0.floor() as i32 - 20,
            y0.floor() as i32 - 20,
            x1.ceil() as i32 + 20,
            y1.ceil() as i32 + 20,
        )
        .clamp_to(self.screen_size);
        let preview_extra = if upd.filled_changed && self.prefs.mini_preview_corner {
            let body_clip = layout.body_clip();
            let (sticky_left, sticky_top, ..) =
                Renderer::sticky_clue_strips(puzzle, layout, self.viewport, body_clip);
            if let (Some(ls), Some(ts)) = (sticky_left, sticky_top) {
                let corner = PixelRect::new(0, body_clip.y0, ls.x1, ts.y1)
                    .expand(4)
                    .clamp_to(self.screen_size);
                (!corner.is_empty()).then_some(corner)
            } else {
                let pr = layout.preview_rect;
                let (px0, py0) =
                    self.viewport.page_to_screen(pr.x0 as f32, pr.y0 as f32, layout.header_h);
                let (px1, py1) =
                    self.viewport.page_to_screen(pr.x1 as f32, pr.y1 as f32, layout.header_h);
                let s_prev = PixelRect::new(
                    px0.floor() as i32 - 8,
                    py0.floor() as i32 - 8,
                    px1.ceil() as i32 + 8,
                    py1.ceil() as i32 + 8,
                )
                .clamp_to(self.screen_size);
                (!s_prev.is_empty()).then_some(s_prev)
            }
        } else {
            None
        };
        if chrome_dirty {
            let chrome = self.puzzle_chrome_refresh_rect(layout, false);
            match preview_extra {
                None => (r, Some(chrome)),
                Some(pr) if layout.style == DesignStyle::Instrument => (r, Some(pr.union(chrome))),
                Some(pr) => (r.union(pr), Some(chrome)),
            }
        } else {
            (r, preview_extra)
        }
    }

    /// Schedules a crisp post-move refresh, automatically upgrading to a flashing `FullClean`
    /// whenever the user's configured `RefreshCadence` interval is reached.
    fn refresh_after_move(&mut self) {
        self.refresh_after_move_rects(self.screen_size.full_rect(), None);
    }

    fn refresh_after_move_rects(&mut self, rect: PixelRect, extra: Option<PixelRect>) {
        self.moves_since_full_clean = self.moves_since_full_clean.saturating_add(1);
        let need_full = self
            .prefs
            .refresh_cadence
            .interval()
            .map(|n| self.moves_since_full_clean >= n)
            .unwrap_or(false);
        if need_full {
            self.mark_full_refresh(RefreshKind::FullClean);
        } else {
            self.mark_partial_refresh_pair(rect, extra, RefreshKind::CleanPartial);
        }
    }

    fn mark_incremental_dirty(&mut self, rect: PixelRect) {
        if rect.is_empty() {
            return;
        }
        let incoming = RefreshRequest::new(rect.clamp_to(self.screen_size), RefreshKind::FastMono);
        self.dirty = Some(match self.dirty {
            Some(prev) => prev.merge(incoming, self.screen_size),
            None => incoming,
        });
    }

    /// Removes puzzle `idx` from the active library shelf while intentionally keeping
    /// its solved history & progress sheet intact (so WebPBN always remembers what you solved!).
    fn remove_puzzle_from_library(&mut self, idx: usize) {
        if idx >= self.puzzles.len() {
            return;
        }
        self.flush_pending_doc(false);
        let p = self.puzzles.remove(idx);
        self.docs.remove(idx);

        if p.built_in {
            self.meta.removed_builtin_ids.insert(p.id.clone());
        } else {
            remove_library_puzzle_file(&self.data_dir, &p.id, p.disk_folder.as_deref());
        }
        self.meta.pinned_ids.remove(&p.id);
        self.meta.puzzle_folders.remove(&p.id);
        if self.meta.last_opened_id.as_deref() == Some(p.id.as_str()) {
            self.meta.last_opened_id = None;
        }
        // Renumber remaining shelf sequentially
        for (i, pz) in self.puzzles.iter_mut().enumerate() {
            pz.number = i as u32 + 1;
        }
        self.save_meta();
        self.clamp_index_page();
    }

    fn apply_id_migrations(&mut self, migrations: &[(String, String)]) {
        if migrations.is_empty() {
            return;
        }
        let mut stats_changed = false;
        for (old_id, new_id) in migrations {
            for (p, d) in self.puzzles.iter_mut().zip(self.docs.iter_mut()) {
                if &p.id == old_id {
                    p.id = new_id.clone();
                    d.puzzle_id = new_id.clone();
                }
            }
            if self.selected_ids.remove(old_id) {
                self.selected_ids.insert(new_id.clone());
            }
            if self.stats.migrate_puzzle_id(old_id, new_id) {
                stats_changed = true;
            }
        }
        if stats_changed {
            self.save_stats();
        }
    }

    pub(crate) fn reload_all_puzzles(&mut self) {
        let (puzzles, docs) =
            load_all_puzzles_and_docs(&self.data_dir, &mut self.meta, self.prefs.design_style);
        self.puzzles = puzzles;
        self.docs = docs;
        self.save_meta();
        self.clamp_index_page();
    }

    // -------------------------------------------------------------------------
    // LIVE MULTI-SOURCE BROWSING, SEARCH, ID/URL IMPORT & DOWNLOADS
    // -------------------------------------------------------------------------

    pub fn open_online_browser(&mut self) {
        self.screen = Screen::Online;
        self.browse_keyboard_open = false;
        self.keyboard_layer = KeyboardLayer::Lower;
        self.mark_full_refresh(RefreshKind::FullClean);
        if !self.browse_loaded_once && self.online_rx.is_none() {
            self.trigger_catalog_search();
        }
    }

    pub fn trigger_catalog_search(&mut self) {
        if self.online_rx.is_some() {
            return;
        }
        if self.last_online_failed {
            self.wifi_retry_requested = true;
        }
        self.browse_keyboard_open = false;
        self.browse_filters_open = false;

        if let Some(direct) = self.browse_query.detect_direct_import() {
            let canon = direct.canonical_id();
            if let Some(existing_idx) = self.puzzles.iter().position(|p| p.id == canon) {
                self.open_puzzle(existing_idx);
                return;
            }
            let next_num = self.puzzles.len() as u32 + 1;
            self.online_status = Some(format!("Importing {}...", direct.button_label()));
            self.online_rx = Some(spawn_fetch_direct(
                direct,
                self.data_dir.clone(),
                next_num,
                self.browse_query.line_logic_only,
                true,
            ));
            self.mark_full_refresh(RefreshKind::CleanPartial);
            return;
        }

        let rx = spawn_catalog_search_with_solved(
            self.browse_query.clone(),
            self.meta.solved_ids.clone(),
        );
        self.online_rx = Some(rx);
        self.online_status = Some(format!("Searching {}...", self.browse_query.source.host_label()));
        self.mark_full_refresh(RefreshKind::FullClean);
    }

    // -------------------------------------------------------------------------
    // TEXT INPUT (SHARED ACROSS WEBPBN SEARCH, LOCAL SEARCH, & FOLDER PROMPTS)
    // -------------------------------------------------------------------------

    pub fn on_text_char(&mut self, ch: char) {
        if ch.is_control() {
            return;
        }
        match self.screen {
            Screen::Online => {
                if self.browse_query.search_text.chars().count() < 120 {
                    let was_empty = self.browse_query.search_text.is_empty();
                    let prev_label = self
                        .browse_query
                        .detect_direct_import()
                        .map(|d| d.button_label());
                    self.browse_query.search_text.push(ch);
                    let next_label = self
                        .browse_query
                        .detect_direct_import()
                        .map(|d| d.button_label());
                    let label_changed = prev_label != next_label;
                    let bar = self.online_search_bar_rect();
                    if label_changed && self.browse_keyboard_open {
                        // Sync both the search bar action pill and the keyboard Submit label.
                        self.mark_partial_refresh_pair(
                            bar,
                            Some(self.keyboard_refresh_rect()),
                            RefreshKind::FastMono,
                        );
                    } else if was_empty || label_changed {
                        // Clear `×` hit button or action label changed; recomposite hits in the bar.
                        self.mark_partial_refresh(bar, RefreshKind::FastMono);
                    } else {
                        self.mark_text_input_only_refresh(bar);
                    }
                }
            }
            Screen::Index if self.local_filters_open => {
                if self.local_query.search_text.chars().count() < 80 {
                    self.local_query.search_text.push(ch);
                    self.index_page = 0;
                    if self.local_keyboard_open {
                        let kb_top = self.keyboard_refresh_rect().y0;
                        let above_kb = PixelRect::new(0, 0, self.screen_size.w as i32, kb_top);
                        self.mark_partial_refresh(above_kb, RefreshKind::FastMono);
                    } else {
                        self.mark_full_refresh(RefreshKind::FastMono);
                    }
                }
            }
            Screen::Folders => {
                if let Some(prompt) = &mut self.folder_prompt {
                    let text = match prompt {
                        FolderPrompt::Creating { text } | FolderPrompt::Renaming { text, .. } => text,
                    };
                    if text.chars().count() < 28 && (ch.is_alphanumeric() || matches!(ch, ' ' | '-' | '_')) {
                        text.push(ch);
                        let rect = self.folder_prompt_input_rect();
                        self.mark_text_input_only_refresh(rect);
                    }
                }
            }
            Screen::Preferences { .. } if self.pref_keypad.is_some() => {
                self.push_keypad_char(ch);
            }
            _ => {}
        }
    }

    pub fn on_text_paste(&mut self, text: &str) {
        for ch in text.trim().chars() {
            if !ch.is_control() {
                self.on_text_char(ch);
            }
        }
    }

    pub fn on_text_backspace(&mut self) {
        match self.screen {
            Screen::Online => {
                let prev_label = self
                    .browse_query
                    .detect_direct_import()
                    .map(|d| d.button_label());
                if self.browse_query.search_text.pop().is_some() {
                    let next_label = self
                        .browse_query
                        .detect_direct_import()
                        .map(|d| d.button_label());
                    let label_changed = prev_label != next_label;
                    let bar = self.online_search_bar_rect();
                    if label_changed && self.browse_keyboard_open {
                        self.mark_partial_refresh_pair(
                            bar,
                            Some(self.keyboard_refresh_rect()),
                            RefreshKind::FastMono,
                        );
                    } else if self.browse_query.search_text.is_empty() || label_changed {
                        // Clear `×` hit button or action label changed; refresh hits in the bar.
                        self.mark_partial_refresh(bar, RefreshKind::FastMono);
                    } else {
                        self.mark_text_input_only_refresh(bar);
                    }
                }
            }
            Screen::Index if self.local_filters_open => {
                if self.local_query.search_text.pop().is_some() {
                    self.index_page = 0;
                    if self.local_keyboard_open {
                        let kb_top = self.keyboard_refresh_rect().y0;
                        let above_kb = PixelRect::new(0, 0, self.screen_size.w as i32, kb_top);
                        self.mark_partial_refresh(above_kb, RefreshKind::FastMono);
                    } else {
                        self.mark_full_refresh(RefreshKind::FastMono);
                    }
                }
            }
            Screen::Folders => {
                if let Some(prompt) = &mut self.folder_prompt {
                    let text = match prompt {
                        FolderPrompt::Creating { text } | FolderPrompt::Renaming { text, .. } => text,
                    };
                    if text.pop().is_some() {
                        let rect = self.folder_prompt_input_rect();
                        self.mark_text_input_only_refresh(rect);
                    }
                }
            }
            Screen::Preferences { .. } => {
                if let Some(kp) = &mut self.pref_keypad {
                    kp.fresh = false;
                    if kp.text.pop().is_some() {
                        self.mark_full_refresh(RefreshKind::CleanPartial);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn on_text_submit(&mut self) {
        match self.screen {
            Screen::Online => {
                self.browse_query.page = 0;
                self.trigger_catalog_search();
            }
            Screen::Index if self.local_filters_open => {
                self.local_keyboard_open = false;
                self.local_filters_open = false;
                self.index_page = 0;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            Screen::Folders => {
                self.submit_folder_prompt();
            }
            Screen::Preferences { .. } if self.pref_keypad.is_some() => {
                self.apply_pref_keypad();
            }
            _ => {}
        }
    }

    pub fn handle_escape(&mut self) -> bool {
        if self.frontlight_modal_open {
            self.frontlight_modal_open = false;
            self.active_light_slider = None;
            self.mark_full_refresh(RefreshKind::FullClean);
            return true;
        }
        if self.settings_reset_modal.is_some() {
            self.settings_reset_modal = None;
            self.mark_full_refresh(RefreshKind::FullClean);
            return true;
        }
        if self.pref_keypad.is_some() {
            self.pref_keypad = None;
            self.mark_full_refresh(RefreshKind::FullClean);
            return true;
        }
        if self.menu_open {
            self.menu_open = false;
            self.menu_confirm_reset = false;
            self.menu_confirm_remove = false;
            self.mark_full_refresh(RefreshKind::FullClean);
            return true;
        }
        if self.puzzle_modal.is_some() {
            self.puzzle_modal = None;
            self.mark_full_refresh(RefreshKind::FullClean);
            return true;
        }
        if self.manage_modal.is_some() {
            self.manage_modal = None;
            self.mark_full_refresh(RefreshKind::FullClean);
            return true;
        }
        if self.manage_mode {
            self.manage_mode = false;
            self.selected_ids.clear();
            self.selected_folders.clear();
            self.mark_full_refresh(RefreshKind::FullClean);
            return true;
        }
        if self.folder_prompt.is_some() {
            self.folder_prompt = None;
            if self.folder_prompt_return_index {
                self.folder_prompt_return_index = false;
                self.screen = Screen::Index;
                self.clamp_index_page();
            }
            self.mark_full_refresh(RefreshKind::FullClean);
            return true;
        }
        if self.browse_keyboard_open {
            self.browse_keyboard_open = false;
            self.mark_full_refresh(RefreshKind::FullClean);
            return true;
        }
        if self.browse_filters_open {
            self.browse_filters_open = false;
            self.mark_full_refresh(RefreshKind::FullClean);
            return true;
        }
        if self.local_keyboard_open {
            self.local_keyboard_open = false;
            self.mark_full_refresh(RefreshKind::FullClean);
            return true;
        }
        if self.local_filters_open {
            self.local_filters_open = false;
            self.mark_full_refresh(RefreshKind::FullClean);
            return true;
        }
        match self.screen {
            Screen::Online => {
                self.browse_keyboard_open = false;
                self.browse_filters_open = false;
                self.online_rx = None;
                self.online_status = None;
                self.screen = Screen::Index;
                self.clamp_index_page();
                self.mark_full_refresh(RefreshKind::FullClean);
                true
            }
            Screen::Folders => {
                self.confirm_delete_folder = None;
                self.screen = Screen::Index;
                self.clamp_index_page();
                self.mark_full_refresh(RefreshKind::FullClean);
                true
            }
            Screen::Statistics { return_to_prefs } => {
                self.online_rx = None;
                self.online_status = None;
                self.pending_history_redownload = None;
                self.screen = match return_to_prefs {
                    Some(ret) => Screen::Preferences { return_to_puzzle: ret },
                    None => Screen::Index,
                };
                self.mark_full_refresh(RefreshKind::FullClean);
                true
            }
            Screen::Preferences { return_to_puzzle } => {
                self.confirm_clear_history = false;
                self.settings_reset_modal = None;
                self.screen = match return_to_puzzle {
                    Some(idx) if idx < self.puzzles.len() => Screen::Puzzle(idx),
                    _ => Screen::Index,
                };
                self.mark_full_refresh(RefreshKind::FullClean);
                true
            }
            Screen::Puzzle(idx) => {
                self.doc_dirty_since_ms = None;
                self.save_doc_durable(idx);
                if self.stats_dirty {
                    self.save_stats();
                }
                self.screen = Screen::Index;
                self.viewport.reset();
                self.mark_full_refresh(RefreshKind::FullClean);
                true
            }
            Screen::Index => {
                if self.local_query.folder != FolderFilter::All {
                    self.local_query.folder = FolderFilter::All;
                    self.index_page = 0;
                    self.manage_mode = false;
                    self.selected_ids.clear();
                    self.selected_folders.clear();
                    self.mark_full_refresh(RefreshKind::FullClean);
                    true
                } else {
                    false
                }
            }
        }
    }

    fn poll_online_events(&mut self) {
        let mut finished = false;
        let mut changed = false;
        let mut needs_full_clean = false;
        let mut auto_open_idx: Option<usize> = None;

        let mut events = Vec::new();
        if let Some(rx) = &self.online_rx {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }

        for ev in events {
            changed = true;
            match ev {
                OnlineEvent::Progress(msg) => {
                    self.online_status = Some(msg);
                }
                OnlineEvent::CatalogLoaded {
                    source,
                    page,
                    total_pages,
                    entries,
                    has_next,
                } => {
                    if source == self.browse_query.source {
                        self.browse_query.page = page;
                        self.browse_total_pages = total_pages;
                        self.browse_entries = entries;
                        self.browse_has_next = has_next;
                        self.browse_loaded_once = true;
                        self.online_status = None;
                        self.last_online_failed = false;
                    }
                    finished = true;
                    needs_full_clean = true;
                }
                OnlineEvent::PuzzleDownloaded {
                    puzzle: boxed_puzzle,
                    auto_open,
                } => {
                    let mut puzzle = *boxed_puzzle;
                    let idx = if let Some(existing) =
                        self.puzzles.iter().position(|p| p.id == puzzle.id)
                    {
                        existing
                    } else {
                        puzzle.number = self.puzzles.len() as u32 + 1;
                        let title = puzzle.title.clone();
                        let w = puzzle.width;
                        let h = puzzle.height;
                        let sheet_path = self
                            .data_dir
                            .join("sheets")
                            .join(format!("{}.json", puzzle.id));
                        let mut doc = PuzzleDoc::load_or_new(&sheet_path, &puzzle.id, w, h);
                        doc.ensure_grid_space(&puzzle, self.prefs.design_style);
                        doc.solved = puzzle.is_grid_solved(&doc.cells);
                        if doc.solved {
                            doc.solved_recorded = true;
                            self.meta.mark_solved(&puzzle.id);
                            self.save_meta();
                        }
                        self.puzzles.push(puzzle);
                        self.docs.push(doc);
                        self.online_status = Some(if self.browse_query.spoiler_free {
                            format!("Saved puzzle ({}×{}).", w, h)
                        } else {
                            format!("Saved \"{}\" ({}×{}).", title, w, h)
                        });
                        self.puzzles.len() - 1
                    };
                    if auto_open {
                        auto_open_idx = Some(idx);
                        finished = true;
                    }
                }
                OnlineEvent::BatchFinished { message, .. } => {
                    self.online_status = Some(message);
                    self.last_online_failed = false;
                    finished = true;
                    needs_full_clean = true;
                }
                OnlineEvent::Error(err) => {
                    self.online_status = Some(err);
                    self.last_online_failed = true;
                    finished = true;
                    needs_full_clean = true;
                }
            }
        }

        if !finished {
            if let Some(rx) = &self.online_rx {
                if matches!(
                    rx.try_recv(),
                    Err(std::sync::mpsc::TryRecvError::Disconnected)
                ) {
                    finished = true;
                    changed = true;
                    needs_full_clean = true;
                }
            }
        }

        if finished {
            self.online_rx = None;
            self.pending_history_redownload = None;
        }

        if let Some(idx) = auto_open_idx {
            self.open_puzzle(idx);
            return;
        }

        if changed && matches!(self.screen, Screen::Online | Screen::Index | Screen::Statistics { .. }) {
            self.mark_full_refresh(if needs_full_clean {
                RefreshKind::FullClean
            } else {
                RefreshKind::CleanPartial
            });
        }
    }

    // -------------------------------------------------------------------------
    // STYLUS / POINTER INPUT
    // -------------------------------------------------------------------------

    pub fn on_pen_down(
        &mut self,
        sx: f32,
        sy: f32,
        pressure: f32,
        raw_barrel: bool,
        raw_tail: bool,
        renderer: &mut Renderer,
    ) {
        self.note_user_activity();
        if self.check_message.is_some() {
            self.check_message = None;
            self.mark_full_refresh(RefreshKind::CleanPartial);
        }
        if self.frontlight_modal_open {
            self.active_light_slider = None;
            for hit in self.frontlight_hits.clone() {
                if hit.rect.contains(sx, sy) {
                    self.handle_frontlight_click(hit.id, sx);
                    return;
                }
            }
            self.frontlight_modal_open = false;
            self.mark_full_refresh(RefreshKind::FullClean);
            return;
        }

        match self.screen {
            Screen::Index => {
                self.index_card_hold = None;
                for hit in self.index_hits.clone() {
                    if hit.rect.contains(sx, sy) {
                        // Normal Library card (Puzzle OR Folder) press: wait for lift (open) OR
                        // 520 ms hold (enter multi-select Manage Mode with that card selected!).
                        // IMPORTANT: leave `down_ms: None` so the very first `tick(now_ms)` stamps
                        // the true live timestamp — preventing stale pre-poll timestamps from EVER
                        // turning a quick tap into a long-press!
                        if !self.manage_mode && self.manage_modal.is_none() {
                            match &hit.id {
                                IndexClick::OpenPuzzle(idx) => {
                                    self.index_card_hold = Some(CardHoldState {
                                        target: CardHoldTarget::Puzzle(*idx),
                                        start_x: sx,
                                        start_y: sy,
                                        down_ms: None,
                                        triggered: false,
                                    });
                                    return;
                                }
                                IndexClick::OpenFolder(name) => {
                                    self.index_card_hold = Some(CardHoldState {
                                        target: CardHoldTarget::Folder(name.clone()),
                                        start_x: sx,
                                        start_y: sy,
                                        down_ms: None,
                                        triggered: false,
                                    });
                                    return;
                                }
                                _ => {}
                            }
                        }
                        self.handle_index_click(hit.id);
                        return;
                    }
                }
                if self.manage_modal.is_some() {
                    self.manage_modal = None;
                    self.mark_full_refresh(RefreshKind::FullClean);
                }
            }
            Screen::Folders => {
                for hit in self.folders_hits.clone() {
                    if hit.rect.contains(sx, sy) {
                        self.handle_folders_click(hit.id);
                        return;
                    }
                }
            }
            Screen::Statistics { return_to_prefs } => {
                for hit in self.stats_hits.clone() {
                    if hit.rect.contains(sx, sy) {
                        match hit.id {
                            StatsClick::Back => {
                                self.online_rx = None;
                                self.online_status = None;
                                self.pending_history_redownload = None;
                                self.screen = match return_to_prefs {
                                    Some(ret) => Screen::Preferences { return_to_puzzle: ret },
                                    None => Screen::Index,
                                };
                                self.mark_full_refresh(RefreshKind::FullClean);
                            }
                            StatsClick::SetScope(sc) => {
                                if self.stats_scope != sc {
                                    self.stats_scope = sc;
                                    self.stats_history_page = 0;
                                    self.mark_full_refresh(RefreshKind::FullClean);
                                }
                            }
                            StatsClick::HistoryPrevPage => {
                                if self.stats_history_page > 0 {
                                    self.stats_history_page -= 1;
                                    self.mark_full_refresh(RefreshKind::FullClean);
                                }
                            }
                            StatsClick::HistoryNextPage => {
                                let per = if self.screen_size.is_landscape() { 14 } else { 12 };
                                let total_pages = self.stats.records.len().max(1).div_ceil(per);
                                if self.stats_history_page + 1 < total_pages {
                                    self.stats_history_page += 1;
                                    self.mark_full_refresh(RefreshKind::FullClean);
                                }
                            }
                            StatsClick::OpenPuzzle(pidx) => {
                                if pidx < self.puzzles.len() {
                                    self.online_rx = None;
                                    self.online_status = None;
                                    self.pending_history_redownload = None;
                                    self.open_puzzle(pidx);
                                }
                            }
                            StatsClick::RestoreStarter(id) => {
                                if self.meta.removed_builtin_ids.remove(&id) {
                                    self.reload_all_puzzles();
                                    self.meta.ensure_starter_folder(&self.puzzles);
                                    self.save_meta();
                                    self.online_status =
                                        Some("Restored starter puzzle to Starter Folio.".into());
                                    self.mark_full_refresh(RefreshKind::FullClean);
                                }
                            }
                            StatsClick::Redownload(id) => {
                                if self.online_rx.is_none() {
                                    if self.last_online_failed {
                                        self.wifi_retry_requested = true;
                                    }
                                    if let Some(rec) = self.stats.records.get(&id).cloned() {
                                        if let Some(target) = redownload_import_for(
                                            &rec.puzzle_id,
                                            rec.source_url.as_deref(),
                                        ) {
                                            let next_num = self.puzzles.len() as u32 + 1;
                                            self.pending_history_redownload = Some(target.clone());
                                            self.online_status = Some(format!(
                                                "Redownloading \"{}\"...",
                                                rec.title
                                            ));
                                            self.online_rx = Some(spawn_fetch_direct(
                                                target,
                                                self.data_dir.clone(),
                                                next_num,
                                                false,
                                                false,
                                            ));
                                            self.mark_full_refresh(RefreshKind::CleanPartial);
                                        }
                                    }
                                }
                            }
                        }
                        return;
                    }
                }
            }
            Screen::Online => {
                for hit in self.online_hits.clone() {
                    if hit.rect.contains(sx, sy) {
                        self.handle_online_click(hit.id);
                        return;
                    }
                }
            }
            Screen::Preferences { return_to_puzzle } => {
                self.active_slider = None;
                for hit in self.pref_hits.clone() {
                    if hit.rect.contains(sx, sy) {
                        if let PrefClick::SliderTrack(target, x0, x1) = hit.id {
                            self.active_slider = Some((target, x0, x1));
                            self.update_slider_from_x(target, sx, x0, x1, RefreshKind::CleanPartial);
                            return;
                        }
                        self.handle_pref_click(hit.id, return_to_puzzle);
                        return;
                    }
                }
                if self.pref_keypad.is_some() {
                    self.pref_keypad = None;
                    self.mark_full_refresh(RefreshKind::FullClean);
                } else if self.settings_reset_modal.is_some() {
                    self.settings_reset_modal = None;
                    self.mark_full_refresh(RefreshKind::FullClean);
                }
            }
            Screen::Puzzle(idx) => {
                if self.puzzle_modal.is_some() {
                    for hit in self.puzzle_modal_hits.clone() {
                        if hit.rect.contains(sx, sy) {
                            match hit.id {
                                IndexClick::CloseModal => {
                                    self.puzzle_modal = None;
                                    self.mark_full_refresh(RefreshKind::FullClean);
                                }
                                IndexClick::SolvedBackToIndex => {
                                    self.puzzle_modal = None;
                                    self.doc_dirty_since_ms = None;
                                    self.save_doc_durable(idx);
                                    if self.stats_dirty {
                                        self.save_stats();
                                    }
                                    self.screen = Screen::Index;
                                    self.viewport.reset();
                                    self.mark_full_refresh(RefreshKind::FullClean);
                                }
                                IndexClick::ModalFolderPage(delta) => {
                                    if let Some(ManageModal::FolderPicker { page, .. }) =
                                        &mut self.puzzle_modal
                                    {
                                        let total_pages = self.meta.folders.len().max(1).div_ceil(7);
                                        let next = (*page as i32 + delta)
                                            .clamp(0, total_pages.saturating_sub(1) as i32)
                                            as usize;
                                        if *page != next {
                                            *page = next;
                                            self.mark_full_refresh(RefreshKind::CleanPartial);
                                        }
                                    }
                                }
                                IndexClick::ModalAssignFolder(pidx, folder) => {
                                    if let Some(p) = self.puzzles.get(pidx).cloned() {
                                        self.meta.assign_folder_for(&p, folder.as_deref());
                                        self.save_meta();
                                    }
                                    self.puzzle_modal = None;
                                    self.mark_full_refresh(RefreshKind::FullClean);
                                }
                                _ => {
                                    self.mark_full_refresh(RefreshKind::FullClean);
                                }
                            }
                            return;
                        }
                    }
                    self.puzzle_modal = None;
                    self.mark_full_refresh(RefreshKind::FullClean);
                    return;
                }

                let layout =
                    PuzzleLayout::compute_for(&self.puzzles[idx], self.prefs.design_style, self.screen_size);

                if layout.menu_hit_rect.contains(sx, sy) {
                    self.menu_open = !self.menu_open;
                    self.menu_confirm_reset = false;
                    self.menu_confirm_remove = false;
                    self.mark_full_refresh(RefreshKind::FullClean);
                    return;
                }
                if self.menu_open {
                    for hit in self.menu_hits.clone() {
                        if hit.rect.contains(sx, sy) {
                            self.handle_menu_action(idx, hit.id);
                            return;
                        }
                    }
                    self.menu_open = false;
                    self.menu_confirm_reset = false;
                    self.menu_confirm_remove = false;
                    self.mark_full_refresh(RefreshKind::FullClean);
                    return;
                }

                if layout.back_hit_rect.contains(sx, sy) {
                    self.doc_dirty_since_ms = None;
                    self.save_doc_durable(idx);
                    if self.stats_dirty {
                        self.save_stats();
                    }
                    self.screen = Screen::Index;
                    self.viewport.reset();
                    self.mark_full_refresh(RefreshKind::FullClean);
                    return;
                }

                // Tapping the chrome strip (where the live zoom % pill sits) resets zoom in one tap.
                if self.viewport.is_zoomed() {
                    let in_chrome_bar = (layout.header_h > 0 && sy < layout.header_h as f32)
                        || (layout.footer_h > 0
                            && sy >= (self.screen_size.h as i32 - layout.footer_h) as f32);
                    if in_chrome_bar {
                        self.viewport.reset();
                        self.hover_page = None;
                        self.mark_full_refresh(RefreshKind::FullClean);
                        return;
                    }
                }

                if !layout.body_clip().contains(sx, sy) {
                    return;
                }
                // Never allow drawing through zoomed sticky clue overlays onto hidden grid cells underneath.
                let (sticky_left, sticky_top, ..) = Renderer::sticky_clue_strips(
                    &self.puzzles[idx],
                    &layout,
                    self.viewport,
                    layout.body_clip(),
                );
                if sticky_left.is_some_and(|r| r.contains(sx, sy))
                    || sticky_top.is_some_and(|r| r.contains(sx, sy))
                {
                    return;
                }

                let tool = self.resolve_active_tool(raw_barrel, raw_tail);
                let (px, py) = self.viewport.screen_to_page(sx, sy, layout.header_h);
                let pt = StrokePoint::new(px, py, pressure);

                let (gest, upd) = ActiveGesture::begin(
                    tool,
                    pt,
                    &mut self.docs[idx],
                    &layout,
                    &self.prefs,
                );
                self.active_gesture = Some(gest);

                if upd.needs_full_recomposite || !upd.changed_cells.is_empty() {
                    self.update_solved_state(idx);
                    let (r, extra) =
                        self.gesture_dirty_screen_rects(&self.puzzles[idx], &layout, &upd, false);
                    self.mark_partial_refresh_pair(r, extra, RefreshKind::CleanPartial);
                } else if matches!(tool, ActiveTool::SmartPencil | ActiveTool::RawPencil) {
                    let gpt = layout.page_point_to_grid(pt);
                    let dirty_r = renderer.draw_live_segment(
                        gpt,
                        gpt,
                        self.prefs.nib_base_px(),
                        self.docs[idx].trial_active,
                        self.viewport,
                        &layout,
                        &self.prefs,
                        sticky_left,
                        sticky_top,
                    );
                    self.mark_incremental_dirty(dirty_r);
                }
            }
        }
    }

    fn handle_index_click(&mut self, click: IndexClick) {
        match click {
            IndexClick::OpenPuzzle(idx) => {
                if self.manage_mode {
                    if let Some(p) = self.puzzles.get(idx) {
                        let id = p.id.clone();
                        if !self.selected_ids.remove(&id) {
                            self.selected_ids.insert(id);
                        }
                    }
                    self.mark_full_refresh(RefreshKind::CleanPartial);
                } else {
                    self.open_puzzle(idx);
                }
            }
            IndexClick::OpenFolder(name) => {
                if self.manage_mode {
                    if !self.selected_folders.remove(&name) {
                        self.selected_folders.insert(name);
                    }
                    self.mark_full_refresh(RefreshKind::CleanPartial);
                } else {
                    self.local_query.folder = FolderFilter::Named(name);
                    self.index_page = 0;
                    self.local_filters_open = false;
                    self.local_keyboard_open = false;
                    self.mark_full_refresh(RefreshKind::FullClean);
                }
            }
            IndexClick::ExitFolder => {
                self.local_query.folder = FolderFilter::All;
                self.index_page = 0;
                self.manage_mode = false;
                self.selected_ids.clear();
                self.selected_folders.clear();
                self.manage_modal = None;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ManageNewFolder => {
                self.manage_modal = None;
                self.folder_prompt = Some(FolderPrompt::Creating {
                    text: String::new(),
                });
                self.folder_prompt_return_index = true;
                self.screen = Screen::Folders;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ManageSelectAllPage => {
                let items = build_library_items(&self.puzzles, &self.docs, &self.meta, &self.local_query);
                let per = self.index_per_page();
                let start = self.index_page * per;
                let page_slice = &items[start..(start + per).min(items.len())];
                let mut page_puzzles = Vec::new();
                let mut page_folders = Vec::new();
                for item in page_slice {
                    match item {
                        LibraryItem::Puzzle(i) => page_puzzles.push(self.puzzles[*i].id.clone()),
                        LibraryItem::Folder(f) => page_folders.push(f.clone()),
                    }
                }
                let all_selected = (!page_puzzles.is_empty() || !page_folders.is_empty())
                    && page_puzzles.iter().all(|id| self.selected_ids.contains(id))
                    && page_folders.iter().all(|f| self.selected_folders.contains(f));
                if all_selected {
                    for id in page_puzzles {
                        self.selected_ids.remove(&id);
                    }
                    for f in page_folders {
                        self.selected_folders.remove(&f);
                    }
                } else {
                    for id in page_puzzles {
                        self.selected_ids.insert(id);
                    }
                    for f in page_folders {
                        self.selected_folders.insert(f);
                    }
                }
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            IndexClick::ManageOpenActions => {
                let pn = self.selected_ids.len();
                let fn_ = self.selected_folders.len();
                if pn == 1 && fn_ == 0 {
                    if let Some(id) = self.selected_ids.iter().next() {
                        if let Some(idx) = self.puzzles.iter().position(|p| &p.id == id) {
                            self.manage_modal = Some(ManageModal::PuzzleActions {
                                idx,
                                confirm_reset: false,
                                confirm_remove: false,
                            });
                            self.mark_full_refresh(RefreshKind::FullClean);
                        }
                    }
                } else if fn_ == 1 && pn == 0 {
                    if let Some(fname) = self.selected_folders.iter().next().cloned() {
                        let (count, _, _, _) =
                            folder_summary(&fname, &self.puzzles, &self.docs, &self.meta);
                        self.manage_modal = Some(ManageModal::FolderActions {
                            name: fname,
                            count,
                            confirm_delete_all: false,
                        });
                        self.mark_full_refresh(RefreshKind::FullClean);
                    }
                } else if pn + fn_ >= 2 {
                    self.manage_modal = Some(ManageModal::BulkActions {
                        puzzle_count: pn,
                        folder_count: fn_,
                        confirm_reset: false,
                        confirm_remove: false,
                    });
                    self.mark_full_refresh(RefreshKind::FullClean);
                }
            }
            IndexClick::ManageDone => {
                self.manage_mode = false;
                self.selected_ids.clear();
                self.selected_folders.clear();
                self.manage_modal = None;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::OpenFrontlight => {
                self.manage_modal = None;
                self.local_keyboard_open = false;
                self.frontlight_modal_open = true;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::OpenSettings => {
                self.confirm_clear_history = false;
                self.settings_reset_modal = None;
                self.pref_keypad = None;
                self.active_slider = None;
                self.screen = Screen::Preferences {
                    return_to_puzzle: None,
                };
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::OpenOnline => self.open_online_browser(),
            IndexClick::OpenFolders => {
                self.folder_prompt = None;
                self.folder_prompt_return_index = false;
                self.folders_page = 0;
                self.confirm_delete_folder = None;
                self.local_filters_open = false;
                self.local_keyboard_open = false;
                self.screen = Screen::Folders;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::OpenStats => {
                self.local_filters_open = false;
                self.local_keyboard_open = false;
                self.manage_mode = false;
                self.selected_ids.clear();
                self.selected_folders.clear();
                self.screen = Screen::Statistics {
                    return_to_prefs: None,
                };
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ExitToKobo => {
                self.flush_all_state();
                self.exit_requested = true;
            }
            IndexClick::ToggleManage => {
                self.manage_mode = !self.manage_mode;
                self.selected_ids.clear();
                self.selected_folders.clear();
                self.manage_modal = None;
                if self.manage_mode {
                    self.local_filters_open = false;
                    self.local_keyboard_open = false;
                }
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ToggleLocalFilters => {
                self.local_filters_open = !self.local_filters_open;
                if !self.local_filters_open {
                    self.local_keyboard_open = false;
                } else {
                    self.manage_mode = false;
                    self.selected_ids.clear();
                    self.selected_folders.clear();
                }
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::FocusLocalSearch => {
                self.local_keyboard_open = !self.local_keyboard_open;
                self.keyboard_layer = KeyboardLayer::Lower;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ClearLocalSearch => {
                self.local_query.search_text.clear();
                self.index_page = 0;
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            IndexClick::LocalKeyChar(ch) => self.on_text_char(ch),
            IndexClick::LocalKeyBackspace => self.on_text_backspace(),
            IndexClick::LocalKeyToggleShift => self.toggle_keyboard_shift(),
            IndexClick::LocalKeyHide => {
                self.local_keyboard_open = false;
                self.keyboard_layer = KeyboardLayer::Lower;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::SetLocalStatus(s) => {
                self.local_query.status = s;
                self.index_page = 0;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::SetLocalSize(s) => {
                self.local_query.size = s;
                self.index_page = 0;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::SetLocalQuality(q) => {
                self.local_query.min_quality = q;
                self.index_page = 0;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::SetLocalDifficulty(d) => {
                self.local_query.difficulty = d;
                self.index_page = 0;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::SetLocalSort(s) => {
                self.local_query.sort = s;
                self.index_page = 0;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ResetLocalFilters => {
                self.local_query.reset();
                self.index_page = 0;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ApplyLocalFilters => {
                self.local_filters_open = false;
                self.local_keyboard_open = false;
                self.index_page = 0;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::PrevPage => {
                if self.index_page > 0 {
                    self.index_page -= 1;
                    self.mark_full_refresh(RefreshKind::FullClean);
                }
            }
            IndexClick::NextPage => {
                if self.index_page + 1 < self.total_index_pages() {
                    self.index_page += 1;
                    self.mark_full_refresh(RefreshKind::FullClean);
                }
            }
            IndexClick::CloseModal => {
                self.manage_modal = None;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ModalOpen(idx) => {
                self.manage_modal = None;
                self.manage_mode = false;
                self.selected_ids.clear();
                self.selected_folders.clear();
                self.open_puzzle(idx);
            }
            IndexClick::ModalPuzzleInfo(idx) => {
                self.manage_modal = Some(ManageModal::PuzzleInfo { idx });
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ModalTogglePin(idx) => {
                if let Some(p) = self.puzzles.get(idx) {
                    let id = p.id.clone();
                    self.meta.toggle_pin(&id);
                    self.save_meta();
                }
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ModalOpenFolderPicker(idx) => {
                self.manage_modal = Some(ManageModal::FolderPicker { idx, page: 0 });
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ModalFolderPage(delta) => {
                let total_pages = self.meta.folders.len().max(1).div_ceil(7);
                match &mut self.manage_modal {
                    Some(ManageModal::FolderPicker { page, .. })
                    | Some(ManageModal::BulkFolderPicker { page, .. }) => {
                        let next = (*page as i32 + delta)
                            .clamp(0, total_pages.saturating_sub(1) as i32)
                            as usize;
                        if *page != next {
                            *page = next;
                            self.mark_full_refresh(RefreshKind::CleanPartial);
                        }
                    }
                    _ => {}
                }
            }
            IndexClick::ModalAssignFolder(idx, folder) => {
                if let Some(p) = self.puzzles.get(idx).cloned() {
                    self.meta.assign_folder_for(&p, folder.as_deref());
                    self.save_meta();
                }
                self.manage_modal = None;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ModalResetSheet(idx) => {
                let confirmed = matches!(
                    self.manage_modal,
                    Some(ManageModal::PuzzleActions {
                        confirm_reset: true,
                        ..
                    })
                );
                if confirmed {
                    if idx < self.docs.len() {
                        self.docs[idx].clear_all();
                        self.docs[idx].solved = false;
                        if self.doc_dirty_since_ms.map(|(i, _)| i) == Some(idx) {
                            self.doc_dirty_since_ms = None;
                        }
                        self.save_doc_durable(idx);
                    }
                    self.manage_modal = None;
                } else {
                    self.manage_modal = Some(ManageModal::PuzzleActions {
                        idx,
                        confirm_reset: true,
                        confirm_remove: false,
                    });
                }
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ModalRemovePuzzle(idx) => {
                let confirmed = matches!(
                    self.manage_modal,
                    Some(ManageModal::PuzzleActions {
                        confirm_remove: true,
                        ..
                    })
                );
                if confirmed {
                    if let Some(p) = self.puzzles.get(idx) {
                        self.selected_ids.remove(&p.id);
                    }
                    self.remove_puzzle_from_library(idx);
                    self.manage_modal = None;
                    if self.selected_ids.is_empty() {
                        self.manage_mode = false;
                    }
                } else {
                    self.manage_modal = Some(ManageModal::PuzzleActions {
                        idx,
                        confirm_reset: false,
                        confirm_remove: true,
                    });
                }
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ModalOpenFolder(name) => {
                self.manage_modal = None;
                self.manage_mode = false;
                self.selected_ids.clear();
                self.selected_folders.clear();
                self.local_query.folder = FolderFilter::Named(name);
                self.index_page = 0;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ModalRenameFolder(old_name) => {
                self.manage_modal = None;
                self.manage_mode = false;
                self.selected_ids.clear();
                self.selected_folders.clear();
                self.folder_prompt = Some(FolderPrompt::Renaming {
                    text: old_name.clone(),
                    old_name,
                });
                self.folder_prompt_return_index = true;
                self.screen = Screen::Folders;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ModalTogglePinFolder(name) => {
                self.meta.toggle_folder_pin(&name);
                self.save_meta();
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ModalDeleteFolderKeep(name) => {
                let migrations = self.meta.delete_folder_with_migrations(&name, &self.data_dir);
                self.apply_id_migrations(&migrations);
                for p in &mut self.puzzles {
                    if p.disk_folder.as_deref() == Some(name.as_str()) {
                        p.disk_folder = None;
                    }
                }
                if self.local_query.folder == FolderFilter::Named(name.clone()) {
                    self.local_query.folder = FolderFilter::All;
                }
                self.selected_folders.remove(&name);
                self.save_meta();
                self.manage_modal = None;
                self.manage_mode = false;
                self.clamp_index_page();
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::ModalDeleteFolderAll(name) => {
                let confirmed = matches!(
                    self.manage_modal,
                    Some(ManageModal::FolderActions {
                        confirm_delete_all: true,
                        ..
                    })
                );
                if confirmed {
                    let mut indices: Vec<usize> = self
                        .puzzles
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| self.meta.folder_of(p) == Some(name.as_str()))
                        .map(|(i, _)| i)
                        .collect();
                    indices.sort_unstable_by(|a, b| b.cmp(a));
                    for idx in indices {
                        self.remove_puzzle_from_library(idx);
                    }
                    let migrations = self.meta.delete_folder_with_migrations(&name, &self.data_dir);
                    self.apply_id_migrations(&migrations);
                    for p in &mut self.puzzles {
                        if p.disk_folder.as_deref() == Some(name.as_str()) {
                            p.disk_folder = None;
                        }
                    }
                    if self.local_query.folder == FolderFilter::Named(name.clone()) {
                        self.local_query.folder = FolderFilter::All;
                    }
                    self.selected_folders.remove(&name);
                    self.save_meta();
                    self.manage_modal = None;
                    self.manage_mode = false;
                    self.clamp_index_page();
                } else {
                    let (count, _, _, _) =
                        folder_summary(&name, &self.puzzles, &self.docs, &self.meta);
                    self.manage_modal = Some(ManageModal::FolderActions {
                        name,
                        count,
                        confirm_delete_all: true,
                    });
                }
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::BulkPin(pin) => {
                for id in &self.selected_ids {
                    if pin {
                        self.meta.pinned_ids.insert(id.clone());
                    } else {
                        self.meta.pinned_ids.remove(id);
                    }
                }
                for fname in &self.selected_folders {
                    if pin {
                        self.meta.pinned_folders.insert(fname.clone());
                    } else {
                        self.meta.pinned_folders.remove(fname);
                    }
                }
                self.save_meta();
                self.manage_modal = None;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::BulkOpenFolderPicker => {
                self.manage_modal = Some(ManageModal::BulkFolderPicker {
                    count: self.selected_ids.len(),
                    page: 0,
                });
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::BulkAssignFolder(folder) => {
                for p in &self.puzzles {
                    if self.selected_ids.contains(&p.id) {
                        self.meta.assign_folder_for(p, folder.as_deref());
                    }
                }
                self.save_meta();
                self.manage_modal = None;
                self.selected_ids.clear();
                self.selected_folders.clear();
                self.manage_mode = false;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::BulkResetSheets => {
                let confirmed = matches!(
                    self.manage_modal,
                    Some(ManageModal::BulkActions {
                        confirm_reset: true,
                        ..
                    })
                );
                if confirmed {
                    let indices: Vec<usize> = self
                        .puzzles
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| self.selected_ids.contains(&p.id))
                        .map(|(i, _)| i)
                        .collect();
                    for idx in indices {
                        self.docs[idx].clear_all();
                        self.docs[idx].solved = false;
                        if self.doc_dirty_since_ms.map(|(i, _)| i) == Some(idx) {
                            self.doc_dirty_since_ms = None;
                        }
                        self.save_doc_durable(idx);
                    }
                    self.manage_modal = None;
                    self.selected_ids.clear();
                    self.selected_folders.clear();
                    self.manage_mode = false;
                } else {
                    self.manage_modal = Some(ManageModal::BulkActions {
                        puzzle_count: self.selected_ids.len(),
                        folder_count: self.selected_folders.len(),
                        confirm_reset: true,
                        confirm_remove: false,
                    });
                }
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::BulkRemovePuzzles => {
                let confirmed = matches!(
                    self.manage_modal,
                    Some(ManageModal::BulkActions {
                        confirm_remove: true,
                        ..
                    })
                );
                if confirmed {
                    let folders_to_del: Vec<String> = self.selected_folders.drain().collect();
                    for fname in folders_to_del {
                        let migrations =
                            self.meta.delete_folder_with_migrations(&fname, &self.data_dir);
                        self.apply_id_migrations(&migrations);
                        for p in &mut self.puzzles {
                            if p.disk_folder.as_deref() == Some(fname.as_str()) {
                                p.disk_folder = None;
                            }
                        }
                        if self.local_query.folder == FolderFilter::Named(fname) {
                            self.local_query.folder = FolderFilter::All;
                        }
                    }
                    let mut indices: Vec<usize> = self
                        .puzzles
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| self.selected_ids.contains(&p.id))
                        .map(|(i, _)| i)
                        .collect();
                    indices.sort_unstable_by(|a, b| b.cmp(a));
                    for idx in indices {
                        self.remove_puzzle_from_library(idx);
                    }
                    self.save_meta();
                    self.selected_ids.clear();
                    self.manage_modal = None;
                    self.manage_mode = false;
                    self.clamp_index_page();
                } else {
                    self.manage_modal = Some(ManageModal::BulkActions {
                        puzzle_count: self.selected_ids.len(),
                        folder_count: self.selected_folders.len(),
                        confirm_reset: false,
                        confirm_remove: true,
                    });
                }
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            IndexClick::SolvedBackToIndex => {}
        }
    }

    fn handle_folders_click(&mut self, click: FoldersClick) {
        if !matches!(click, FoldersClick::DeleteFolder(_)) {
            self.confirm_delete_folder = None;
        }
        match click {
            FoldersClick::Back => {
                self.folder_prompt = None;
                self.screen = Screen::Index;
                self.clamp_index_page();
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            FoldersClick::SelectAll => {
                self.local_query.folder = FolderFilter::All;
                if self.local_query.status == LocalStatusFilter::Pinned {
                    self.local_query.status = LocalStatusFilter::All;
                }
                self.index_page = 0;
                self.screen = Screen::Index;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            FoldersClick::SelectPinned => {
                self.local_query.folder = FolderFilter::All;
                self.local_query.status = LocalStatusFilter::Pinned;
                self.index_page = 0;
                self.screen = Screen::Index;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            FoldersClick::SelectUnsorted => {
                self.local_query.folder = FolderFilter::Unsorted;
                self.index_page = 0;
                self.screen = Screen::Index;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            FoldersClick::SelectNamed(name) => {
                self.local_query.folder = FolderFilter::Named(name);
                self.index_page = 0;
                self.screen = Screen::Index;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            FoldersClick::StartNewFolder => {
                self.folder_prompt = Some(FolderPrompt::Creating {
                    text: String::new(),
                });
                self.keyboard_layer = KeyboardLayer::Lower;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            FoldersClick::StartRenameFolder(old_name) => {
                self.folder_prompt = Some(FolderPrompt::Renaming {
                    text: old_name.clone(),
                    old_name,
                });
                self.keyboard_layer = KeyboardLayer::Lower;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            FoldersClick::DeleteFolder(name) => {
                if self.confirm_delete_folder.as_deref() == Some(name.as_str()) {
                    self.confirm_delete_folder = None;
                    let migrations = self.meta.delete_folder_with_migrations(&name, &self.data_dir);
                    self.apply_id_migrations(&migrations);
                    for p in &mut self.puzzles {
                        if p.disk_folder.as_deref() == Some(name.as_str()) {
                            p.disk_folder = None;
                        }
                    }
                    if self.local_query.folder == FolderFilter::Named(name) {
                        self.local_query.folder = FolderFilter::All;
                    }
                    self.save_meta();
                    self.clamp_folders_page();
                    self.mark_full_refresh(RefreshKind::FullClean);
                } else {
                    self.confirm_delete_folder = Some(name);
                    self.mark_full_refresh(RefreshKind::CleanPartial);
                }
            }
            FoldersClick::PrevPage => {
                self.clamp_folders_page();
                if self.folders_page > 0 {
                    self.folders_page -= 1;
                    self.mark_full_refresh(RefreshKind::FullClean);
                }
            }
            FoldersClick::NextPage => {
                self.folders_page = self.folders_page.saturating_add(1);
                self.clamp_folders_page();
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            FoldersClick::KeyChar(ch) => self.on_text_char(ch),
            FoldersClick::KeyBackspace => self.on_text_backspace(),
            FoldersClick::ToggleShift => self.toggle_keyboard_shift(),
            FoldersClick::ClearName => {
                if let Some(prompt) = &mut self.folder_prompt {
                    let changed = match prompt {
                        FolderPrompt::Creating { text } | FolderPrompt::Renaming { text, .. } => {
                            let non_empty = !text.is_empty();
                            text.clear();
                            non_empty
                        }
                    };
                    if changed {
                        let rect = self.folder_prompt_input_rect();
                        self.mark_text_input_only_refresh(rect);
                    }
                }
            }
            FoldersClick::CancelName => {
                self.folder_prompt = None;
                if self.folder_prompt_return_index {
                    self.folder_prompt_return_index = false;
                    self.screen = Screen::Index;
                }
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            FoldersClick::SubmitName => self.submit_folder_prompt(),
        }
    }

    fn submit_folder_prompt(&mut self) {
        let Some(prompt) = self.folder_prompt.take() else {
            return;
        };
        match prompt {
            FolderPrompt::Creating { text } => {
                if self.meta.create_folder(&text, &self.data_dir).is_some() {
                    self.save_meta();
                }
            }
            FolderPrompt::Renaming { old_name, text } => {
                if let Some((new_name, migrations)) =
                    self.meta
                        .rename_folder_with_migrations(&old_name, &text, &self.data_dir)
                {
                    self.apply_id_migrations(&migrations);
                    for p in &mut self.puzzles {
                        if p.disk_folder.as_deref() == Some(old_name.as_str()) {
                            p.disk_folder = Some(new_name.clone());
                        }
                    }
                    if self.local_query.folder == FolderFilter::Named(old_name) {
                        self.local_query.folder = FolderFilter::Named(new_name);
                    }
                    self.save_meta();
                }
            }
        }
        if self.folder_prompt_return_index {
            self.folder_prompt_return_index = false;
            self.screen = Screen::Index;
            self.clamp_index_page();
        }
        self.mark_full_refresh(RefreshKind::FullClean);
    }

    fn handle_online_click(&mut self, click: OnlineClick) {
        match click {
            OnlineClick::Back => {
                self.browse_keyboard_open = false;
                self.browse_filters_open = false;
                self.online_rx = None;
                self.online_status = None;
                self.clamp_index_page();
                self.screen = Screen::Index;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            OnlineClick::SelectSource(src) => {
                if self.browse_query.source != src {
                    self.browse_query.source = src;
                    self.browse_query.page = 0;
                    self.browse_entries.clear();
                    self.browse_total_pages = None;
                    self.browse_has_next = false;
                    self.browse_keyboard_open = false;
                    self.browse_filters_open = false;
                    self.online_rx = None;
                    self.online_status = None;
                    self.trigger_catalog_search();
                }
            }
            OnlineClick::ToggleFilters => {
                self.browse_filters_open = !self.browse_filters_open;
                if self.browse_filters_open {
                    self.browse_keyboard_open = false;
                }
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            OnlineClick::FocusSearch => {
                self.browse_keyboard_open = !self.browse_keyboard_open;
                self.keyboard_layer = KeyboardLayer::Lower;
                if self.browse_keyboard_open {
                    self.browse_filters_open = false;
                }
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            OnlineClick::ClearSearch => {
                self.browse_query.search_text.clear();
                self.browse_query.page = 0;
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            OnlineClick::SubmitSearch => {
                self.browse_query.page = 0;
                self.trigger_catalog_search();
            }
            OnlineClick::SetSize(s) => {
                self.browse_query.size = s;
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            OnlineClick::SetQuality(q) => {
                self.browse_query.min_quality = q;
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            OnlineClick::SetDifficulty(d) => {
                self.browse_query.difficulty = d;
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            OnlineClick::SetSort(s) => {
                self.browse_query.sort = s;
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            OnlineClick::SetHanjieTag(t) => {
                self.browse_query.hanjie_tag = t;
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            OnlineClick::SetHanjieSort(s) => {
                self.browse_query.hanjie_sort = s;
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            OnlineClick::SetNonDbCollection(c) => {
                self.browse_query.nondb_collection = c;
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            OnlineClick::SetNonDbSort(s) => {
                self.browse_query.nondb_sort = s;
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            OnlineClick::ToggleLineLogic => {
                self.browse_query.line_logic_only = !self.browse_query.line_logic_only;
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            OnlineClick::ToggleSpoilerFree => {
                self.browse_query.spoiler_free = !self.browse_query.spoiler_free;
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            OnlineClick::CycleSolvedFilter => {
                self.browse_query.solved_filter = self.browse_query.solved_filter.next();
                if self.browse_query.source == OnlineSource::NonogramDb {
                    self.browse_query.page = 0;
                    self.trigger_catalog_search();
                } else {
                    self.mark_full_refresh(RefreshKind::CleanPartial);
                }
            }
            OnlineClick::ResetFilters => {
                self.browse_query.reset_filters();
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            OnlineClick::ApplyFilters => {
                self.browse_query.page = 0;
                self.trigger_catalog_search();
            }
            OnlineClick::PrevPage => {
                if self.browse_query.page > 0 {
                    self.browse_query.page -= 1;
                    self.trigger_catalog_search();
                }
            }
            OnlineClick::NextPage => {
                if self.browse_has_next {
                    self.browse_query.page += 1;
                    self.trigger_catalog_search();
                }
            }
            OnlineClick::GetPuzzle(orig_idx) => {
                if self.online_rx.is_some() {
                    return;
                }
                if self.last_online_failed {
                    self.wifi_retry_requested = true;
                }
                let Some(entry) = self.browse_entries.get(orig_idx).cloned() else {
                    return;
                };
                let next_num = self.puzzles.len() as u32 + 1;
                let label = entry_display_label(&entry, self.browse_query.spoiler_free);
                self.online_status = Some(format!(
                    "Downloading {} from {}...",
                    label,
                    entry.source.short_name()
                ));
                self.online_rx = Some(spawn_fetch_entry(
                    entry,
                    self.data_dir.clone(),
                    next_num,
                    false,
                    self.browse_query.line_logic_only,
                    self.browse_query.spoiler_free,
                ));
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            OnlineClick::OpenDownloaded(idx) => {
                if idx < self.puzzles.len() {
                    self.open_puzzle(idx);
                }
            }
            OnlineClick::GetAllOnPage => {
                if self.online_rx.is_some() {
                    return;
                }
                if self.last_online_failed {
                    self.wifi_retry_requested = true;
                }
                let batch: Vec<CatalogEntry> = self
                    .browse_entries
                    .iter()
                    .filter(|e| {
                        self.browse_query
                            .solved_filter
                            .matches(self.meta.is_solved(e.canonical_id()))
                    })
                    .cloned()
                    .collect();
                let existing: HashSet<String> = self.puzzles.iter().map(|p| p.id.clone()).collect();
                let next_num = self.puzzles.len() as u32 + 1;
                self.online_rx = Some(spawn_fetch_batch(
                    batch,
                    self.data_dir.clone(),
                    existing,
                    next_num,
                    self.browse_query.line_logic_only,
                    self.browse_query.spoiler_free,
                ));
                self.online_status = Some("Downloading page...".into());
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            OnlineClick::KeyChar(ch) => self.on_text_char(ch),
            OnlineClick::KeyBackspace => self.on_text_backspace(),
            OnlineClick::ToggleShift => self.toggle_keyboard_shift(),
            OnlineClick::ToggleSymbols => self.toggle_keyboard_symbols(),
            OnlineClick::KeyHideKeyboard => {
                self.browse_keyboard_open = false;
                self.keyboard_layer = KeyboardLayer::Lower;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
        }
    }

    fn keyboard_refresh_rect(&self) -> PixelRect {
        let sw = self.screen_size.w as i32;
        let sh = self.screen_size.h as i32;
        let key_h = if self.screen_size.is_landscape() { 72 } else { 88 };
        let kb_top = sh - (18 + 5 * key_h + 4 * 10 + 18);
        PixelRect::new(0, kb_top, sw, sh).clamp_to(self.screen_size)
    }

    fn toggle_keyboard_shift(&mut self) {
        self.keyboard_layer = match self.keyboard_layer {
            KeyboardLayer::Upper => KeyboardLayer::Lower,
            KeyboardLayer::Lower | KeyboardLayer::Symbols => KeyboardLayer::Upper,
        };
        self.mark_partial_refresh(self.keyboard_refresh_rect(), RefreshKind::CleanPartial);
    }

    fn toggle_keyboard_symbols(&mut self) {
        self.keyboard_layer = match self.keyboard_layer {
            KeyboardLayer::Symbols => KeyboardLayer::Lower,
            KeyboardLayer::Lower | KeyboardLayer::Upper => KeyboardLayer::Symbols,
        };
        self.mark_partial_refresh(self.keyboard_refresh_rect(), RefreshKind::CleanPartial);
    }

    pub fn on_pen_move(&mut self, sx: f32, sy: f32, pressure: f32, renderer: &mut Renderer) {
        self.note_user_activity();
        if let Some((target, x0, x1)) = self.active_light_slider {
            self.update_light_slider_from_x(target, sx, x0, x1);
            return;
        }
        if let Some((target, x0, x1)) = self.active_slider {
            self.update_slider_from_x(target, sx, x0, x1, RefreshKind::CleanPartial);
            return;
        }
        if let Some(h) = &self.index_card_hold {
            if !h.triggered && (sx - h.start_x).hypot(sy - h.start_y) > 56.0 {
                self.index_card_hold = None;
            }
        }
        let Screen::Puzzle(idx) = self.screen else {
            return;
        };
        let layout =
            PuzzleLayout::compute_for(&self.puzzles[idx], self.prefs.design_style, self.screen_size);
        let (sticky_left, sticky_top, ..) = Renderer::sticky_clue_strips(
            &self.puzzles[idx],
            &layout,
            self.viewport,
            layout.body_clip(),
        );
        // Never allow dragging across zoomed sticky clue overlays to modify hidden cells or smear live ink over clues.
        if !layout.body_clip().contains(sx, sy)
            || sticky_left.is_some_and(|r| r.contains(sx, sy))
            || sticky_top.is_some_and(|r| r.contains(sx, sy))
        {
            return;
        }
        let (px, py) = self.viewport.screen_to_page(sx, sy, layout.header_h);
        let pt = StrokePoint::new(px, py, pressure);

        let Some(gest) = &mut self.active_gesture else {
            return;
        };

        let prev_pt = gest.stroke.as_ref().and_then(|s| s.points.last().copied());
        let upd = gest.extend(pt, &mut self.docs[idx], &layout, &self.prefs);
        let prev_span = self.live_span_count;
        self.live_span_count = upd.live_span_count;
        let span_changed = prev_span != self.live_span_count;

        if upd.needs_full_recomposite || !upd.changed_cells.is_empty() {
            self.update_solved_state(idx);
            let (r, extra) =
                self.gesture_dirty_screen_rects(&self.puzzles[idx], &layout, &upd, span_changed);
            self.mark_partial_refresh_pair(r, extra, RefreshKind::CleanPartial);
        } else {
            if let (Some(a), Some(stroke)) = (prev_pt, &gest.stroke) {
                if let Some(&b) = stroke.points.last() {
                    if a != b && !gest.is_cell_live_snapped(layout.grid_to_cell(b.x, b.y)) {
                        let dirty_r = renderer.draw_live_segment(
                            a,
                            b,
                            stroke.base_width,
                            stroke.is_trial,
                            self.viewport,
                            &layout,
                            &self.prefs,
                            sticky_left,
                            sticky_top,
                        );
                        self.mark_incremental_dirty(dirty_r);
                    }
                }
            }
            if span_changed {
                let chrome = self.puzzle_chrome_refresh_rect(&layout, false);
                self.mark_chrome_only_refresh(chrome, RefreshKind::FastMono);
            }
        }
    }

    pub fn on_pen_up(&mut self) {
        self.note_user_activity();
        if self.active_light_slider.take().is_some() {
            self.mark_frontlight_only_refresh();
            return;
        }
        if self.active_slider.take().is_some() {
            self.save_prefs();
            // Always finish every slider drag/tap with a full clean E-Ink sweep so the readout is crystal clear!
            self.mark_full_refresh(RefreshKind::FullClean);
            return;
        }
        if let Some(h) = self.index_card_hold.take() {
            if !h.triggered && self.screen == Screen::Index {
                match h.target {
                    CardHoldTarget::Puzzle(idx) => self.open_puzzle(idx),
                    CardHoldTarget::Folder(name) => {
                        self.local_query.folder = FolderFilter::Named(name);
                        self.index_page = 0;
                        self.local_filters_open = false;
                        self.local_keyboard_open = false;
                        self.mark_full_refresh(RefreshKind::FullClean);
                    }
                }
            }
            return;
        }
        let Some(gest) = self.active_gesture.take() else {
            return;
        };
        let had_live_span = self.live_span_count.take().is_some();
        let Screen::Puzzle(idx) = self.screen else {
            return;
        };
        let layout =
            PuzzleLayout::compute_for(&self.puzzles[idx], self.prefs.design_style, self.screen_size);
        let upd = gest.finish(&mut self.docs[idx], &layout, &self.prefs);
        let needs_settle_rect =
            upd.dirty_bounds.is_some() || upd.needs_full_recomposite || !upd.changed_cells.is_empty();
        if upd.committed_changes || needs_settle_rect {
            self.mark_doc_dirty(idx);
            self.update_solved_state(idx);
        }

        if let Some((solved_idx, new_best)) = self.pending_solved_modal.take() {
            if solved_idx == idx && self.docs[idx].solved {
                self.doc_dirty_since_ms = None;
                self.save_doc_durable(idx);
                self.puzzle_modal = Some(ManageModal::PuzzleSolved { idx, new_best });
                self.mark_full_refresh(RefreshKind::FullClean);
                return;
            }
        }

        // Settle completed live-drawn strokes with a targeted crisp WFM_GC16 or periodic FullClean;
        // Erase / FillBlack / MarkCross already CleanPartial-blitted each touched cell during drag,
        // so on pen-up we skip redundant full-screen redraws unless periodic FullClean is due.
        if self.docs[idx].solved && self.puzzle_modal.is_some() {
            self.mark_full_refresh(RefreshKind::FullClean);
        } else if needs_settle_rect {
            let (r, extra) =
                self.gesture_dirty_screen_rects(&self.puzzles[idx], &layout, &upd, had_live_span);
            self.refresh_after_move_rects(r, extra);
        } else if upd.committed_changes {
            self.moves_since_full_clean = self.moves_since_full_clean.saturating_add(1);
            let need_full = self
                .prefs
                .refresh_cadence
                .interval()
                .is_some_and(|n| self.moves_since_full_clean >= n);
            if need_full {
                self.mark_full_refresh(RefreshKind::FullClean);
            } else if had_live_span {
                let chrome = self.puzzle_chrome_refresh_rect(&layout, false);
                self.mark_chrome_only_refresh(chrome, RefreshKind::CleanPartial);
            }
        } else if had_live_span {
            let chrome = self.puzzle_chrome_refresh_rect(&layout, false);
            self.mark_chrome_only_refresh(chrome, RefreshKind::CleanPartial);
        }
    }

    pub fn on_pen_hover(&mut self, screen_pos: Option<(f32, f32)>) {
        if !self.prefs.hover_margin_ticks || self.active_gesture.is_some() {
            return;
        }
        let Screen::Puzzle(idx) = self.screen else {
            return;
        };
        if self.menu_open || self.puzzle_modal.is_some() || self.frontlight_modal_open {
            return;
        }
        let layout =
            PuzzleLayout::compute_for(&self.puzzles[idx], self.prefs.design_style, self.screen_size);
        let body_clip = layout.body_clip();
        let (sticky_left, sticky_top, ..) =
            Renderer::sticky_clue_strips(&self.puzzles[idx], &layout, self.viewport, body_clip);
        let next_page = screen_pos.and_then(|(sx, sy)| {
            if !body_clip.contains(sx, sy)
                || sticky_left.is_some_and(|r| r.contains(sx, sy))
                || sticky_top.is_some_and(|r| r.contains(sx, sy))
            {
                None
            } else {
                Some(self.viewport.screen_to_page(sx, sy, layout.header_h))
            }
        });
        let prev_cell = self.hover_page.and_then(|(x, y)| layout.page_to_cell(x, y));
        let next_cell = next_page.and_then(|(x, y)| layout.page_to_cell(x, y));
        self.hover_page = next_page;
        if prev_cell != next_cell {
            if next_cell.is_some() {
                self.note_user_activity();
            }
            let (gx0, gy0) = self.viewport.page_to_screen(
                layout.grid_rect.x0 as f32,
                layout.grid_rect.y0 as f32,
                layout.header_h,
            );
            let row_x = sticky_left.map_or(gx0.round() as i32, |ls| ls.x1);
            let col_y = sticky_top.map_or(gy0.round() as i32, |ts| ts.y1);
            let row_clip = match (sticky_left, sticky_top) {
                (Some(ls), Some(ts)) => {
                    PixelRect::new(ls.x0, ls.y0.max(ts.y1), ls.x1, ls.y1).intersect(body_clip)
                }
                (Some(ls), None) => ls.intersect(body_clip),
                (None, Some(ts)) => {
                    PixelRect::new(body_clip.x0, body_clip.y0.max(ts.y1), body_clip.x1, body_clip.y1)
                }
                (None, None) => body_clip,
            };
            let col_clip = match (sticky_top, sticky_left) {
                (Some(ts), Some(ls)) => {
                    PixelRect::new(ts.x0.max(ls.x1), ts.y0, ts.x1, ts.y1).intersect(body_clip)
                }
                (Some(ts), None) => ts.intersect(body_clip),
                (None, Some(ls)) => {
                    PixelRect::new(body_clip.x0.max(ls.x1), body_clip.y0, body_clip.x1, body_clip.y1)
                }
                (None, None) => body_clip,
            };
            let screen_sz = self.screen_size;
            let row_tick = |r: usize| -> PixelRect {
                let cr = layout.cell_rect(r, 0);
                let (_, y0) = self.viewport.page_to_screen(0.0, cr.y0 as f32, layout.header_h);
                let (_, y1) = self.viewport.page_to_screen(0.0, cr.y1 as f32, layout.header_h);
                PixelRect::new(row_x - 12, y0.floor() as i32 - 4, row_x + 2, y1.ceil() as i32 + 4)
                    .intersect(row_clip)
                    .clamp_to(screen_sz)
            };
            let col_tick = |c: usize| -> PixelRect {
                let cr = layout.cell_rect(0, c);
                let (x0, _) = self.viewport.page_to_screen(cr.x0 as f32, 0.0, layout.header_h);
                let (x1, _) = self.viewport.page_to_screen(cr.x1 as f32, 0.0, layout.header_h);
                PixelRect::new(x0.floor() as i32 - 4, col_y - 12, x1.ceil() as i32 + 4, col_y + 2)
                    .intersect(col_clip)
                    .clamp_to(screen_sz)
            };

            let prev_r = prev_cell.map(|(r, _)| r);
            let next_r = next_cell.map(|(r, _)| r);
            let prev_c = prev_cell.map(|(_, c)| c);
            let next_c = next_cell.map(|(_, c)| c);

            let mut row_dirty = PixelRect::new(0, 0, 0, 0);
            let mut col_dirty = PixelRect::new(0, 0, 0, 0);
            if prev_r != next_r {
                if let Some(r) = prev_r {
                    row_dirty = row_dirty.union(row_tick(r));
                }
                if let Some(r) = next_r {
                    row_dirty = row_dirty.union(row_tick(r));
                }
            }
            if prev_c != next_c {
                if let Some(c) = prev_c {
                    col_dirty = col_dirty.union(col_tick(c));
                }
                if let Some(c) = next_c {
                    col_dirty = col_dirty.union(col_tick(c));
                }
            }
            let (primary, extra) = match (!row_dirty.is_empty(), !col_dirty.is_empty()) {
                (true, true) => (row_dirty, Some(col_dirty)),
                (true, false) => (row_dirty, None),
                (false, true) => (col_dirty, None),
                (false, false) => (PixelRect::new(0, 0, 0, 0), None),
            };
            if !primary.is_empty() {
                if !self.needs_recomposite && !self.is_hold_action_active(ButtonHoldAction::LeanBackPeek) {
                    self.mark_hover_only_refresh(primary, extra);
                } else {
                    self.mark_partial_refresh_pair(primary, extra, RefreshKind::FastMono);
                }
            }
        }
    }

    pub fn on_zoom(&mut self, factor: f32, anchor_sx: f32, anchor_sy: f32) {
        self.note_user_activity();
        let Screen::Puzzle(idx) = self.screen else {
            return;
        };
        if self.menu_open || self.puzzle_modal.is_some() || self.frontlight_modal_open {
            return;
        }
        let layout =
            PuzzleLayout::compute_for(&self.puzzles[idx], self.prefs.design_style, self.screen_size);
        let prev = self.viewport;
        self.viewport.zoom_around(
            factor,
            anchor_sx,
            anchor_sy,
            layout.header_h,
            layout.footer_h,
            self.screen_size,
        );
        if self.viewport != prev {
            self.hover_page = None;
            self.mark_full_refresh(RefreshKind::CleanPartial);
        }
    }

    pub fn on_zoom_end(&mut self) {
        self.note_user_activity();
        if matches!(self.screen, Screen::Puzzle(_)) {
            self.hover_page = None;
            self.mark_full_refresh(RefreshKind::FullClean);
        }
    }

    pub fn on_pan(&mut self, dsx: f32, dsy: f32) {
        self.note_user_activity();
        let Screen::Puzzle(idx) = self.screen else {
            return;
        };
        if self.menu_open || self.puzzle_modal.is_some() || self.frontlight_modal_open || !self.viewport.is_zoomed() {
            return;
        }
        let layout =
            PuzzleLayout::compute_for(&self.puzzles[idx], self.prefs.design_style, self.screen_size);
        let prev = self.viewport;
        self.viewport.pan_by_screen_delta(
            dsx,
            dsy,
            layout.header_h,
            layout.footer_h,
            self.screen_size,
        );
        if self.viewport != prev {
            self.hover_page = None;
            self.mark_full_refresh(RefreshKind::FastMono);
        }
    }

    /// Fires a crisp full-clean E-Ink refresh when finishing a zoomed 1-finger pan.
    pub fn on_pan_end(&mut self) {
        self.note_user_activity();
        if matches!(self.screen, Screen::Puzzle(_)) {
            self.hover_page = None;
            self.mark_full_refresh(RefreshKind::FullClean);
        }
    }

    // -------------------------------------------------------------------------
    // PHYSICAL BUTTONS & TICK
    // -------------------------------------------------------------------------

    pub fn on_button_down(&mut self, btn: PhysicalButton, now_ms: u64) {
        self.last_now_ms = now_ms;
        self.last_input_ms = now_ms;
        self.last_wake_activity_ms = now_ms;
        let double_action = match btn {
            PhysicalButton::Top => self.prefs.top_button_double_tap,
            PhysicalButton::Bottom => self.prefs.bottom_button_double_tap,
        };
        let tracker = match btn {
            PhysicalButton::Top => &mut self.top_btn,
            PhysicalButton::Bottom => &mut self.bottom_btn,
        };
        if tracker.down_since_ms.is_some() {
            return;
        }
        if let Some(prev_up) = tracker.pending_tap_at_ms {
            if now_ms.saturating_sub(prev_up) <= BUTTON_DOUBLE_TAP_MS
                && double_action != ButtonDoubleTapAction::Disabled
            {
                tracker.pending_tap_at_ms = None;
                tracker.down_since_ms = Some(now_ms);
                tracker.hold_triggered = false;
                tracker.double_tap_triggered = true;
                if let Screen::Puzzle(idx) = self.screen {
                    if !self.is_modal_or_menu_open() {
                        self.execute_double_tap_action(idx, double_action);
                    }
                } else if double_action == ButtonDoubleTapAction::RefreshScreen {
                    self.mark_full_refresh(RefreshKind::FullClean);
                }
                return;
            }
        }
        tracker.pending_tap_at_ms = None;
        tracker.down_since_ms = Some(now_ms);
        tracker.hold_triggered = false;
        tracker.double_tap_triggered = false;
    }

    pub fn tick(&mut self, now_ms: u64) {
        self.last_now_ms = now_ms;
        if self.input_activity_pending {
            self.last_input_ms = now_ms;
            self.last_wake_activity_ms = now_ms;
            self.input_activity_pending = false;
        }
        self.poll_online_events();

        // Flush debounced puzzle-sheet edits quietly after 4 s of pen-up idle
        if let Some((_, t0)) = self.doc_dirty_since_ms {
            if self.active_gesture.is_none()
                && now_ms.saturating_sub(t0) >= DOC_AUTOSAVE_DEBOUNCE_MS
            {
                self.flush_pending_doc(false);
            }
        }

        // Advance active solve timer under the hood (always tracks even if on-screen display is hidden!).
        // Automatically pauses when solved, menu/modal open, sleeping, or idle for >= 90 seconds.
        if let Screen::Puzzle(idx) = self.screen {
            let active_now = idx < self.docs.len()
                && !self.docs[idx].solved
                && !self.menu_open
                && self.puzzle_modal.is_none()
                && !self.frontlight_modal_open
                && now_ms.saturating_sub(self.last_input_ms) < IDLE_AUTO_PAUSE_MS;

            if active_now {
                if let Some(prev) = self.timer_last_tick_ms {
                    // poll() may sleep up to ~60 s between ticks (minute cadence) to save battery;
                    // suspend explicitly resets timer_last_tick_ms = None, so no huge jumps occur.
                    let step_cap = 62_000;
                    let delta = now_ms.saturating_sub(prev).min(step_cap);
                    self.timer_frac_ms += delta;
                    if self.timer_frac_ms >= 1000 {
                        let secs = self.timer_frac_ms / 1000;
                        self.timer_frac_ms %= 1000;
                        self.docs[idx].elapsed_secs =
                            self.docs[idx].elapsed_secs.saturating_add(secs);
                        let date_key = self.local_time.date_key();
                        self.stats.add_active_seconds(&date_key, secs);
                        self.stats_dirty = true;
                    }
                }
                self.timer_last_tick_ms = Some(now_ms);
            } else {
                self.timer_last_tick_ms = None;
            }

            // Chrome-only refresh when visible live timer, minute clock, or battery changes
            if !self.menu_open
                && self.puzzle_modal.is_none()
                && !self.frontlight_modal_open
                && self.active_gesture.is_none()
            {
                let cur_clock_min = (self.prefs.clock_mode != ClockMode::Off)
                    .then(|| self.local_time.minute_key());
                let cur_timer_min = (self.prefs.timer_mode != TimerMode::Off)
                    .then(|| self.docs[idx].elapsed_secs / 60);
                let cur_timer_sec = (self.prefs.timer_mode == TimerMode::LiveSeconds)
                    .then(|| self.docs[idx].elapsed_secs);
                let cur_bat = self.visible_battery();

                let minute_or_bat_changed = cur_clock_min != self.last_rendered_clock_min
                    || cur_timer_min != self.last_rendered_timer_min
                    || cur_bat != self.last_rendered_battery;
                let second_changed = cur_timer_sec != self.last_rendered_timer_sec;

                if minute_or_bat_changed || second_changed {
                    let layout = PuzzleLayout::compute_for(
                        &self.puzzles[idx],
                        self.prefs.design_style,
                        self.screen_size,
                    );
                    let strip = self.puzzle_chrome_refresh_rect(&layout, !minute_or_bat_changed);
                    // Per-second live ticks use zero-flash FastMono (WFM_DU); minute boundaries &
                    // battery updates crisp up cleanly with non-flashing CleanPartial (WFM_GC16)!
                    let kind = if minute_or_bat_changed {
                        RefreshKind::CleanPartial
                    } else {
                        RefreshKind::FastMono
                    };
                    self.mark_chrome_only_refresh(strip, kind);
                }
            }
        } else {
            self.timer_last_tick_ms = None;
        }

        // Check Home/Library card (Puzzle OR Folder) long-press -> enters multi-select Manage Mode!
        if let Some(h) = &mut self.index_card_hold {
            let down_ms = *h.down_ms.get_or_insert(now_ms);
            if !h.triggered && now_ms.saturating_sub(down_ms) >= CARD_LONG_PRESS_MS {
                h.triggered = true;
                match h.target.clone() {
                    CardHoldTarget::Puzzle(idx) => {
                        if let Some(p) = self.puzzles.get(idx) {
                            self.manage_mode = true;
                            self.local_filters_open = false;
                            self.local_keyboard_open = false;
                            self.selected_ids.insert(p.id.clone());
                            self.mark_full_refresh(RefreshKind::FullClean);
                        }
                    }
                    CardHoldTarget::Folder(fname) => {
                        self.manage_mode = true;
                        self.local_filters_open = false;
                        self.local_keyboard_open = false;
                        self.selected_folders.insert(fname);
                        self.mark_full_refresh(RefreshKind::FullClean);
                    }
                }
            }
        }

        let mut top_triggered = false;
        let mut bottom_triggered = false;
        if let Some(t0) = self.top_btn.down_since_ms {
            if !self.top_btn.hold_triggered
                && !self.top_btn.double_tap_triggered
                && now_ms.saturating_sub(t0) >= BUTTON_HOLD_MS
            {
                self.top_btn.hold_triggered = true;
                top_triggered = true;
            }
        }
        if let Some(t0) = self.bottom_btn.down_since_ms {
            if !self.bottom_btn.hold_triggered
                && !self.bottom_btn.double_tap_triggered
                && now_ms.saturating_sub(t0) >= BUTTON_HOLD_MS
            {
                self.bottom_btn.hold_triggered = true;
                bottom_triggered = true;
            }
        }
        if top_triggered || bottom_triggered {
            if let Screen::Puzzle(idx) = self.screen {
                let mut need_full = false;
                let mut need_chrome = false;
                for (fired, action) in [
                    (top_triggered, self.prefs.top_button_hold),
                    (bottom_triggered, self.prefs.bottom_button_hold),
                ] {
                    if !fired {
                        continue;
                    }
                    match action {
                        ButtonHoldAction::LeanBackPeek | ButtonHoldAction::HideNotesPeek => {
                            need_full = true;
                        }
                        ButtonHoldAction::RawPencilLock => {
                            need_chrome = true;
                        }
                        ButtonHoldAction::EraseHold | ButtonHoldAction::Disabled => {}
                    }
                }
                if need_full {
                    self.mark_full_refresh(RefreshKind::FullClean);
                } else if need_chrome && !self.is_modal_or_menu_open() && idx < self.puzzles.len() {
                    let layout = PuzzleLayout::compute_for(
                        &self.puzzles[idx],
                        self.prefs.design_style,
                        self.screen_size,
                    );
                    self.mark_chrome_only_refresh(
                        self.puzzle_chrome_refresh_rect(&layout, false),
                        RefreshKind::CleanPartial,
                    );
                }
            }
        }

        // Flush deferred single-tap once the 320 ms double-tap window expires cleanly
        if let Some(t_up) = self.top_btn.pending_tap_at_ms {
            if now_ms.saturating_sub(t_up) >= BUTTON_DOUBLE_TAP_MS {
                self.top_btn.pending_tap_at_ms = None;
                self.fire_single_tap(PhysicalButton::Top);
            }
        }
        if let Some(t_up) = self.bottom_btn.pending_tap_at_ms {
            if now_ms.saturating_sub(t_up) >= BUTTON_DOUBLE_TAP_MS {
                self.bottom_btn.pending_tap_at_ms = None;
                self.fire_single_tap(PhysicalButton::Bottom);
            }
        }
    }

    pub fn on_button_up(&mut self, btn: PhysicalButton, now_ms: u64) {
        let double_action = match btn {
            PhysicalButton::Top => self.prefs.top_button_double_tap,
            PhysicalButton::Bottom => self.prefs.bottom_button_double_tap,
        };
        let (was_down, was_hold, was_double) = match btn {
            PhysicalButton::Top => {
                let down = self.top_btn.down_since_ms.is_some();
                let h = self.top_btn.hold_triggered;
                let d = self.top_btn.double_tap_triggered;
                self.top_btn.down_since_ms = None;
                self.top_btn.hold_triggered = false;
                self.top_btn.double_tap_triggered = false;
                (down, h, d)
            }
            PhysicalButton::Bottom => {
                let down = self.bottom_btn.down_since_ms.is_some();
                let h = self.bottom_btn.hold_triggered;
                let d = self.bottom_btn.double_tap_triggered;
                self.bottom_btn.down_since_ms = None;
                self.bottom_btn.hold_triggered = false;
                self.bottom_btn.double_tap_triggered = false;
                (down, h, d)
            }
        };

        // Ignore orphan ButtonUp events (e.g., releasing a page-turn button used to wake from sleep!).
        if !was_down || was_double {
            return;
        }
        if was_hold {
            if let Screen::Puzzle(idx) = self.screen {
                let hold_action = match btn {
                    PhysicalButton::Top => self.prefs.top_button_hold,
                    PhysicalButton::Bottom => self.prefs.bottom_button_hold,
                };
                match hold_action {
                    ButtonHoldAction::LeanBackPeek | ButtonHoldAction::HideNotesPeek => {
                        self.mark_full_refresh(RefreshKind::FullClean);
                    }
                    ButtonHoldAction::RawPencilLock
                        if !self.is_modal_or_menu_open() && idx < self.puzzles.len() =>
                    {
                        let layout = PuzzleLayout::compute_for(
                            &self.puzzles[idx],
                            self.prefs.design_style,
                            self.screen_size,
                        );
                        self.mark_chrome_only_refresh(
                            self.puzzle_chrome_refresh_rect(&layout, false),
                            RefreshKind::CleanPartial,
                        );
                    }
                    ButtonHoldAction::RawPencilLock
                    | ButtonHoldAction::EraseHold
                    | ButtonHoldAction::Disabled => {}
                }
            }
            return;
        }

        // On Puzzle screens with a double-tap binding enabled, wait up to 320 ms for a second press;
        // everywhere else (or when double-tap is Off), fire single-tap immediately with zero delay.
        let use_double_window = matches!(self.screen, Screen::Puzzle(_))
            && !self.is_modal_or_menu_open()
            && double_action != ButtonDoubleTapAction::Disabled;
        if use_double_window {
            match btn {
                PhysicalButton::Top => self.top_btn.pending_tap_at_ms = Some(now_ms),
                PhysicalButton::Bottom => self.bottom_btn.pending_tap_at_ms = Some(now_ms),
            }
        } else {
            self.fire_single_tap(btn);
        }
    }

    fn fire_single_tap(&mut self, btn: PhysicalButton) {
        if self.frontlight_modal_open {
            if btn == PhysicalButton::Top {
                self.frontlight_modal_open = false;
                self.active_light_slider = None;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            return;
        }
        let tap_action = match btn {
            PhysicalButton::Top => self.prefs.top_button_tap,
            PhysicalButton::Bottom => self.prefs.bottom_button_tap,
        };

        match self.screen {
            Screen::Puzzle(idx) => {
                if self.puzzle_modal.is_some() {
                    if btn == PhysicalButton::Top {
                        self.puzzle_modal = None;
                        self.mark_full_refresh(RefreshKind::FullClean);
                    }
                    return;
                }
                if self.menu_open {
                    if btn == PhysicalButton::Top {
                        self.menu_open = false;
                        self.menu_confirm_reset = false;
                        self.menu_confirm_remove = false;
                        self.mark_full_refresh(RefreshKind::FullClean);
                    }
                    return;
                }
                self.execute_tap_action(idx, tap_action);
            }
            Screen::Index => {
                if self.manage_modal.is_some() {
                    if btn == PhysicalButton::Top {
                        self.manage_modal = None;
                        self.mark_full_refresh(RefreshKind::FullClean);
                    }
                    return;
                }
                if self.local_keyboard_open {
                    if btn == PhysicalButton::Top {
                        self.local_keyboard_open = false;
                        self.keyboard_layer = KeyboardLayer::Lower;
                        self.mark_full_refresh(RefreshKind::FullClean);
                    }
                    return;
                }
                if self.local_filters_open {
                    if btn == PhysicalButton::Top {
                        self.local_filters_open = false;
                        self.mark_full_refresh(RefreshKind::FullClean);
                    }
                    return;
                }
                match btn {
                    PhysicalButton::Top => {
                        if self.index_page > 0 {
                            self.index_page -= 1;
                            self.mark_full_refresh(RefreshKind::FullClean);
                        }
                    }
                    PhysicalButton::Bottom => {
                        if self.index_page + 1 < self.total_index_pages() {
                            self.index_page += 1;
                            self.mark_full_refresh(RefreshKind::FullClean);
                        }
                    }
                }
            }
            Screen::Online => {
                if self.browse_keyboard_open {
                    if btn == PhysicalButton::Top {
                        self.browse_keyboard_open = false;
                        self.keyboard_layer = KeyboardLayer::Lower;
                        self.mark_full_refresh(RefreshKind::FullClean);
                    }
                    return;
                }
                if self.browse_filters_open {
                    if btn == PhysicalButton::Top {
                        self.browse_filters_open = false;
                        self.mark_full_refresh(RefreshKind::FullClean);
                    }
                    return;
                }
                match btn {
                    PhysicalButton::Top => {
                        if self.browse_query.page > 0 {
                            self.browse_query.page -= 1;
                            self.trigger_catalog_search();
                        }
                    }
                    PhysicalButton::Bottom => {
                        if self.browse_has_next {
                            self.browse_query.page += 1;
                            self.trigger_catalog_search();
                        }
                    }
                }
            }
            Screen::Folders => {
                if btn == PhysicalButton::Top {
                    if self.folder_prompt.is_some() {
                        self.folder_prompt = None;
                        self.keyboard_layer = KeyboardLayer::Lower;
                        if self.folder_prompt_return_index {
                            self.folder_prompt_return_index = false;
                            self.screen = Screen::Index;
                        }
                    } else {
                        self.screen = Screen::Index;
                    }
                    self.mark_full_refresh(RefreshKind::FullClean);
                }
            }
            Screen::Statistics { return_to_prefs } => {
                if btn == PhysicalButton::Top {
                    self.online_rx = None;
                    self.online_status = None;
                    self.pending_history_redownload = None;
                    self.screen = match return_to_prefs {
                        Some(ret) => Screen::Preferences { return_to_puzzle: ret },
                        None => Screen::Index,
                    };
                    self.mark_full_refresh(RefreshKind::FullClean);
                }
            }
            Screen::Preferences { return_to_puzzle } => {
                if btn == PhysicalButton::Top {
                    if self.pref_keypad.is_some() {
                        self.pref_keypad = None;
                        self.mark_full_refresh(RefreshKind::FullClean);
                        return;
                    }
                    if self.settings_reset_modal.is_some() {
                        self.settings_reset_modal = None;
                        self.mark_full_refresh(RefreshKind::FullClean);
                        return;
                    }
                    self.confirm_clear_history = false;
                    self.active_slider = None;
                    self.screen = match return_to_puzzle {
                        Some(idx) if idx < self.puzzles.len() => Screen::Puzzle(idx),
                        _ => Screen::Index,
                    };
                    self.mark_full_refresh(RefreshKind::FullClean);
                }
            }
        }
    }

    fn execute_double_tap_action(&mut self, idx: usize, action: ButtonDoubleTapAction) {
        match action {
            ButtonDoubleTapAction::ResetZoom => {
                if self.viewport.is_zoomed() {
                    self.viewport.reset();
                }
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            ButtonDoubleTapAction::RefreshScreen => {
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            ButtonDoubleTapAction::ToggleTrial => {
                self.mark_doc_dirty(idx);
                if self.docs[idx].has_trial_marks() {
                    self.docs[idx].commit_trial();
                    self.update_solved_state(idx);
                } else if self.docs[idx].trial_active {
                    self.docs[idx].trial_active = false;
                } else {
                    self.docs[idx].start_trial();
                }
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            ButtonDoubleTapAction::CheckAnswerKey => {
                self.handle_menu_action(idx, MenuAction::CheckAnswerKey);
            }
            ButtonDoubleTapAction::BrushNotes => {
                self.docs[idx].brush_pencil_notes();
                self.mark_doc_dirty(idx);
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            ButtonDoubleTapAction::Disabled => {}
        }
    }

    fn execute_tap_action(&mut self, idx: usize, action: ButtonTapAction) {
        match action {
            ButtonTapAction::Undo => {
                if self.docs[idx].undo() {
                    self.mark_doc_dirty(idx);
                    self.update_solved_state(idx);
                    self.refresh_after_move();
                }
            }
            ButtonTapAction::Redo => {
                if self.docs[idx].redo() {
                    self.mark_doc_dirty(idx);
                    self.update_solved_state(idx);
                    self.refresh_after_move();
                }
            }
            ButtonTapAction::ResetZoom => {
                if self.viewport.is_zoomed() {
                    self.viewport.reset();
                    self.mark_full_refresh(RefreshKind::FullClean);
                }
            }
            ButtonTapAction::ToggleTrial => {
                self.mark_doc_dirty(idx);
                if self.docs[idx].has_trial_marks() {
                    self.docs[idx].commit_trial();
                    self.update_solved_state(idx);
                } else if self.docs[idx].trial_active {
                    self.docs[idx].trial_active = false;
                } else {
                    self.docs[idx].start_trial();
                }
                self.mark_full_refresh(RefreshKind::CleanPartial);
            }
            ButtonTapAction::Disabled => {}
        }
    }

    fn resolve_active_tool(&self, raw_barrel: bool, raw_tail: bool) -> ActiveTool {
        if let Some(act) = self.prefs.resolve_stylus_action(raw_barrel, raw_tail) {
            match act {
                StylusAction::Erase => return ActiveTool::Erase,
                StylusAction::FillBlack => return ActiveTool::FillBlack,
                StylusAction::PencilOnly => return ActiveTool::RawPencil,
                StylusAction::MarkCross => return ActiveTool::MarkCross,
                StylusAction::Disabled => {}
            }
        }

        if self.is_hold_action_active(ButtonHoldAction::EraseHold) {
            return ActiveTool::Erase;
        }
        if self.is_hold_action_active(ButtonHoldAction::RawPencilLock) {
            return ActiveTool::RawPencil;
        }

        ActiveTool::SmartPencil
    }

    pub fn open_puzzle(&mut self, idx: usize) {
        if idx >= self.puzzles.len() {
            return;
        }
        self.flush_pending_doc(true);
        self.puzzles[idx].ensure_solution_computed();
        self.meta.last_opened_id = Some(self.puzzles[idx].id.clone());
        self.save_meta();
        self.screen = Screen::Puzzle(idx);
        self.viewport.reset();
        self.menu_open = false;
        self.menu_confirm_reset = false;
        self.menu_confirm_remove = false;
        self.puzzle_modal = if self.docs[idx].solved {
            Some(ManageModal::PuzzleSolved {
                idx,
                new_best: false,
            })
        } else {
            None
        };
        self.last_input_ms = self.last_now_ms;
        self.last_wake_activity_ms = self.last_now_ms;
        self.input_activity_pending = true;
        self.timer_last_tick_ms = None;
        self.timer_frac_ms = 0;
        self.browse_keyboard_open = false;
        self.local_keyboard_open = false;
        self.check_message = None;
        self.hover_page = None;
        self.mark_full_refresh(RefreshKind::FullClean);
    }

    pub fn handle_menu_action(&mut self, idx: usize, action: MenuAction) {
        if action != MenuAction::RemovePuzzle && action != MenuAction::ClearPage {
            self.menu_open = false;
            self.menu_confirm_reset = false;
            self.menu_confirm_remove = false;
        }
        match action {
            MenuAction::BackToIndex => {
                self.doc_dirty_since_ms = None;
                self.save_doc_durable(idx);
                if self.stats_dirty {
                    self.save_stats();
                }
                self.screen = Screen::Index;
                self.viewport.reset();
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            MenuAction::PuzzleInfo => {
                self.puzzle_modal = Some(ManageModal::PuzzleInfo { idx });
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            MenuAction::TogglePin => {
                let id = self.puzzles[idx].id.clone();
                self.meta.toggle_pin(&id);
                self.save_meta();
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            MenuAction::MoveToFolder => {
                self.puzzle_modal = Some(ManageModal::FolderPicker { idx, page: 0 });
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            MenuAction::ToggleTrial => {
                if self.docs[idx].trial_active {
                    self.docs[idx].trial_active = false;
                } else {
                    self.docs[idx].start_trial();
                }
                self.mark_doc_dirty(idx);
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            MenuAction::CommitTrial => {
                self.mark_doc_dirty(idx);
                self.docs[idx].commit_trial();
                self.update_solved_state(idx);
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            MenuAction::DiscardTrial => {
                self.mark_doc_dirty(idx);
                self.docs[idx].discard_trial();
                self.update_solved_state(idx);
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            MenuAction::BrushPencilNotes => {
                self.docs[idx].brush_pencil_notes();
                self.mark_doc_dirty(idx);
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            MenuAction::CheckAnswerKey => {
                if self.puzzles[idx].is_grid_solved(&self.docs[idx].cells) {
                    self.check_message = Some("Answer Key: Exact match — puzzle complete.".into());
                } else if !self.puzzles[idx].has_answer_key() {
                    self.check_message =
                        Some("Not solved yet (this puzzle has no answer key).".into());
                } else {
                    if !self.docs[idx].solved {
                        self.docs[idx].checks_used = self.docs[idx].checks_used.saturating_add(1);
                        self.mark_doc_dirty(idx);
                    }
                    let (wrong, missing) =
                        self.puzzles[idx].check_against_answer_key(&self.docs[idx].cells);
                    self.check_message = Some(if wrong == 0 && missing == 0 {
                        "Answer Key: Exact match — puzzle complete.".into()
                    } else if wrong == 0 {
                        format!(
                            "No errors so far ({} square{} left).",
                            missing,
                            if missing == 1 { "" } else { "s" }
                        )
                    } else {
                        format!(
                            "{} misplaced square{} ({} left).",
                            wrong,
                            if wrong == 1 { "" } else { "s" },
                            missing
                        )
                    });
                }
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            MenuAction::RefreshScreen => {
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            MenuAction::ResetZoom => {
                self.viewport.reset();
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            MenuAction::OpenFrontlight => {
                self.frontlight_modal_open = true;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            MenuAction::OpenPreferences => {
                self.confirm_clear_history = false;
                self.settings_reset_modal = None;
                self.pref_keypad = None;
                self.active_slider = None;
                self.screen = Screen::Preferences {
                    return_to_puzzle: Some(idx),
                };
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            MenuAction::ClearPage => {
                if self.menu_confirm_reset {
                    self.menu_open = false;
                    self.menu_confirm_reset = false;
                    self.menu_confirm_remove = false;
                    self.docs[idx].clear_all();
                    self.docs[idx].solved = false;
                    if self.doc_dirty_since_ms.map(|(i, _)| i) == Some(idx) {
                        self.doc_dirty_since_ms = None;
                    }
                    self.save_doc_durable(idx);
                    self.mark_full_refresh(RefreshKind::FullClean);
                } else {
                    self.menu_confirm_reset = true;
                    self.menu_confirm_remove = false;
                    self.mark_full_refresh(RefreshKind::CleanPartial);
                }
            }
            MenuAction::RemovePuzzle => {
                if self.menu_confirm_remove {
                    self.menu_open = false;
                    self.menu_confirm_reset = false;
                    self.menu_confirm_remove = false;
                    self.remove_puzzle_from_library(idx);
                    self.screen = Screen::Index;
                    self.viewport.reset();
                    self.mark_full_refresh(RefreshKind::FullClean);
                } else {
                    self.menu_confirm_remove = true;
                    self.menu_confirm_reset = false;
                    self.mark_full_refresh(RefreshKind::CleanPartial);
                }
            }
            MenuAction::ExitToKobo => {
                self.menu_open = false;
                self.flush_all_state();
                self.exit_requested = true;
            }
        }
    }

    fn update_slider_from_x(
        &mut self,
        target: SliderTarget,
        sx: f32,
        x0: i32,
        x1: i32,
        kind: RefreshKind,
    ) {
        let span = (x1 - x0).max(1) as f32;
        let t = ((sx - x0 as f32) / span).clamp(0.0, 1.0);
        let changed = match target {
            SliderTarget::PencilBoldness => {
                // Snap cleanly in 0.05 mm increments on track drag for crisp E-Ink readability
                // (manual numeric keypad allows any exact 0.01 mm value!).
                let raw_mm = MIN_NIB_MM + t * (MAX_NIB_MM - MIN_NIB_MM);
                let snapped = ((raw_mm * 20.0).round() / 20.0).clamp(MIN_NIB_MM, MAX_NIB_MM);
                if (self.prefs.nib_boldness_mm - snapped).abs() >= 0.005 {
                    self.prefs.set_nib_boldness_mm(snapped);
                    true
                } else {
                    false
                }
            }
            SliderTarget::FillPercent => {
                // Snap cleanly in 5% increments on track drag (manual keypad allows any exact integer 5–100%!).
                let raw_pct = MIN_FILL_PERCENT as f32
                    + t * (MAX_FILL_PERCENT - MIN_FILL_PERCENT) as f32;
                let snapped = ((raw_pct / 5.0).round() as u8 * 5)
                    .clamp(MIN_FILL_PERCENT, MAX_FILL_PERCENT);
                if self.prefs.fill_percent != snapped {
                    self.prefs.set_fill_percent(snapped);
                    true
                } else {
                    false
                }
            }
        };
        if changed {
            self.save_prefs();
            self.mark_full_refresh(kind);
        }
    }

    fn push_keypad_char(&mut self, ch: char) {
        let Some(kp) = &mut self.pref_keypad else {
            return;
        };
        let allow_dot = kp.target == SliderTarget::PencilBoldness;
        if !(ch.is_ascii_digit() || (allow_dot && ch == '.')) {
            return;
        }
        if kp.fresh {
            kp.text.clear();
            kp.fresh = false;
        }
        if ch == '.' {
            if kp.text.contains('.') {
                return;
            }
            if kp.text.is_empty() {
                kp.text.push('0');
            }
        }
        let max_len = if allow_dot { 5 } else { 3 };
        if kp.text.len() < max_len {
            kp.text.push(ch);
            self.mark_full_refresh(RefreshKind::CleanPartial);
        }
    }

    fn apply_pref_keypad(&mut self) {
        let Some(kp) = self.pref_keypad.take() else {
            return;
        };
        match kp.target {
            SliderTarget::PencilBoldness => {
                if let Ok(v) = kp.text.trim().parse::<f32>() {
                    self.prefs.set_nib_boldness_mm(v);
                }
            }
            SliderTarget::FillPercent => {
                if let Ok(v) = kp.text.trim().parse::<f32>() {
                    self.prefs.set_fill_percent(v.round().clamp(0.0, 100.0) as u8);
                }
            }
        }
        self.save_prefs();
        self.mark_full_refresh(RefreshKind::FullClean);
    }

    fn handle_frontlight_click(&mut self, click: LightModalClick, sx: f32) {
        match click {
            LightModalClick::Close => {
                self.frontlight_modal_open = false;
                self.active_light_slider = None;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
            LightModalClick::BrightnessOff => {
                if self.frontlight.brightness != 0 {
                    self.frontlight.brightness = 0;
                    self.frontlight_dirty = true;
                    self.mark_frontlight_only_refresh();
                }
            }
            LightModalClick::BrightnessStep(delta) => {
                let next = (self.frontlight.brightness as i32 + delta).clamp(0, 100) as u8;
                if self.frontlight.brightness != next {
                    self.frontlight.brightness = next;
                    self.frontlight_dirty = true;
                    self.mark_frontlight_only_refresh();
                }
            }
            LightModalClick::BrightnessTrack(x0, x1) => {
                self.active_light_slider = Some((LightSliderTarget::Brightness, x0, x1));
                self.update_light_slider_from_x(LightSliderTarget::Brightness, sx, x0, x1);
            }
            LightModalClick::WarmthStep(delta) => {
                let next = (self.frontlight.warmth as i32 + delta).clamp(0, 100) as u8;
                if self.frontlight.warmth != next {
                    self.frontlight.warmth = next;
                    self.frontlight_dirty = true;
                    self.mark_frontlight_only_refresh();
                }
            }
            LightModalClick::WarmthTrack(x0, x1) => {
                self.active_light_slider = Some((LightSliderTarget::Warmth, x0, x1));
                self.update_light_slider_from_x(LightSliderTarget::Warmth, sx, x0, x1);
            }
            LightModalClick::SleepNow => {
                self.frontlight_modal_open = false;
                self.active_light_slider = None;
                self.sleep_requested = true;
                self.mark_full_refresh(RefreshKind::FullClean);
            }
        }
    }

    fn update_light_slider_from_x(&mut self, target: LightSliderTarget, sx: f32, x0: i32, x1: i32) {
        let span = (x1 - x0).max(1) as f32;
        let t = ((sx - x0 as f32) / span).clamp(0.0, 1.0);
        let changed = match target {
            LightSliderTarget::Brightness => {
                let snapped = ((t * 20.0).round() as u8 * 5).min(100);
                if self.frontlight.brightness != snapped {
                    self.frontlight.brightness = snapped;
                    true
                } else {
                    false
                }
            }
            LightSliderTarget::Warmth => {
                let snapped = ((t * 10.0).round() as u8 * 10).min(100);
                if self.frontlight.warmth != snapped {
                    self.frontlight.warmth = snapped;
                    true
                } else {
                    false
                }
            }
        };
        if changed {
            self.frontlight_dirty = true;
            self.mark_frontlight_only_refresh();
        }
    }

    fn handle_pref_click(&mut self, click: PrefClick, return_to_puzzle: Option<usize>) {
        if click != PrefClick::ClearSolvedHistory {
            self.confirm_clear_history = false;
        }
        let mut refresh_kind = RefreshKind::CleanPartial;
        match click {
            PrefClick::Back => {
                self.pref_keypad = None;
                self.active_slider = None;
                self.confirm_clear_history = false;
                self.settings_reset_modal = None;
                self.screen = match return_to_puzzle {
                    Some(idx) if idx < self.puzzles.len() => Screen::Puzzle(idx),
                    _ => Screen::Index,
                };
                self.mark_full_refresh(RefreshKind::FullClean);
                return;
            }
            PrefClick::SwitchTab(tab) => {
                self.pref_keypad = None;
                self.active_slider = None;
                self.settings_reset_modal = None;
                self.prefs_tab = tab;
                self.mark_full_refresh(RefreshKind::FullClean);
                return;
            }
            PrefClick::ResetDefaults => {
                self.settings_reset_modal = Some(SettingsResetModal::default());
                self.mark_full_refresh(RefreshKind::FullClean);
                return;
            }
            PrefClick::CloseResetModal => {
                self.settings_reset_modal = None;
                self.mark_full_refresh(RefreshKind::FullClean);
                return;
            }
            PrefClick::ResetTabDefaults => {
                match self.prefs_tab {
                    PrefsTab::Pen => self.prefs.reset_pen_defaults(),
                    PrefsTab::Grid => self.prefs.reset_grid_defaults(),
                    PrefsTab::Buttons => self.prefs.reset_buttons_defaults(),
                    PrefsTab::Style => {
                        self.prefs.reset_style_defaults();
                        self.viewport.reset();
                        self.clamp_index_page();
                    }
                }
                self.settings_reset_modal = None;
                refresh_kind = RefreshKind::FullClean;
            }
            PrefClick::ResetAllDefaults => {
                if let Some(mut modal) = self.settings_reset_modal {
                    if modal.confirm_all_settings {
                        self.prefs.reset_to_defaults();
                        self.settings_reset_modal = None;
                        self.viewport.reset();
                        self.clamp_index_page();
                        refresh_kind = RefreshKind::FullClean;
                    } else {
                        modal.confirm_all_settings = true;
                        modal.confirm_factory = false;
                        self.settings_reset_modal = Some(modal);
                        self.mark_full_refresh(RefreshKind::CleanPartial);
                        return;
                    }
                }
            }
            PrefClick::ToggleFactoryWipeHistory => {
                if let Some(mut modal) = self.settings_reset_modal {
                    modal.wipe_history = !modal.wipe_history;
                    modal.confirm_factory = false;
                    self.settings_reset_modal = Some(modal);
                    self.mark_full_refresh(RefreshKind::CleanPartial);
                }
                return;
            }
            PrefClick::FactoryResetApp => {
                if let Some(mut modal) = self.settings_reset_modal {
                    if modal.confirm_factory {
                        self.factory_reset(modal.wipe_history);
                        return;
                    } else {
                        modal.confirm_factory = true;
                        modal.confirm_all_settings = false;
                        self.settings_reset_modal = Some(modal);
                        self.mark_full_refresh(RefreshKind::CleanPartial);
                        return;
                    }
                }
            }
            PrefClick::SetStyle(s) => {
                self.prefs.design_style = s;
                self.viewport.reset();
                self.clamp_index_page();
                refresh_kind = RefreshKind::FullClean;
            }
            PrefClick::SetColorTheme(ct) => {
                self.prefs.color_theme = ct;
                refresh_kind = RefreshKind::FullClean;
            }
            PrefClick::SetPenHardware(hw) => self.prefs.pen_hardware = hw,
            PrefClick::SetThumbAction(a) => self.prefs.thumb_action = a,
            PrefClick::SetTailAction(a) => self.prefs.tail_action = a,
            PrefClick::SliderStep(target, delta) => {
                match target {
                    SliderTarget::PencilBoldness => {
                        let next = self.prefs.nib_boldness_mm + delta as f32 * 0.05;
                        self.prefs.set_nib_boldness_mm(next);
                    }
                    SliderTarget::FillPercent => {
                        let next = (self.prefs.fill_percent as i32 + delta * 5)
                            .clamp(MIN_FILL_PERCENT as i32, MAX_FILL_PERCENT as i32)
                            as u8;
                        self.prefs.set_fill_percent(next);
                    }
                }
                refresh_kind = RefreshKind::FullClean;
            }
            PrefClick::SliderTrack(..) => return,
            PrefClick::OpenKeypad(target) => {
                let text = match target {
                    SliderTarget::PencilBoldness => format!("{:.2}", self.prefs.nib_boldness_mm),
                    SliderTarget::FillPercent => format!("{}", self.prefs.fill_percent),
                };
                self.pref_keypad = Some(PrefKeypad {
                    target,
                    text,
                    fresh: true,
                });
                self.mark_full_refresh(RefreshKind::FullClean);
                return;
            }
            PrefClick::KeypadChar(ch) => {
                self.push_keypad_char(ch);
                return;
            }
            PrefClick::KeypadBackspace => {
                if let Some(kp) = &mut self.pref_keypad {
                    kp.fresh = false;
                    kp.text.pop();
                    self.mark_full_refresh(RefreshKind::CleanPartial);
                }
                return;
            }
            PrefClick::KeypadClear => {
                if let Some(kp) = &mut self.pref_keypad {
                    kp.fresh = false;
                    kp.text.clear();
                    self.mark_full_refresh(RefreshKind::CleanPartial);
                }
                return;
            }
            PrefClick::KeypadCancel => {
                self.pref_keypad = None;
                self.mark_full_refresh(RefreshKind::FullClean);
                return;
            }
            PrefClick::KeypadApply => {
                self.apply_pref_keypad();
                return;
            }
            PrefClick::TogglePressure => {
                self.prefs.pressure_sensitivity = !self.prefs.pressure_sensitivity
            }
            PrefClick::ToggleAutoFillLineBack => {
                self.prefs.auto_fill_line_back = !self.prefs.auto_fill_line_back;
                refresh_kind = RefreshKind::FullClean;
            }
            PrefClick::ToggleAutoFillShaded => {
                self.prefs.auto_fill_shaded = !self.prefs.auto_fill_shaded;
                refresh_kind = RefreshKind::FullClean;
            }
            PrefClick::ToggleLiveTrailing => {
                self.prefs.live_trailing_fill = !self.prefs.live_trailing_fill
            }
            PrefClick::ToggleAutoXLine => {
                self.prefs.auto_x_line_enabled = !self.prefs.auto_x_line_enabled
            }
            PrefClick::ToggleAutoXSingle => {
                self.prefs.auto_x_single_enabled = !self.prefs.auto_x_single_enabled
            }
            PrefClick::ToggleZebraBands => self.prefs.clue_zebra_bands = !self.prefs.clue_zebra_bands,
            PrefClick::ToggleBorderTicks => {
                self.prefs.border_index_ticks = !self.prefs.border_index_ticks
            }
            PrefClick::ToggleHoverTicks => {
                self.prefs.hover_margin_ticks = !self.prefs.hover_margin_ticks
            }
            PrefClick::ToggleDragCounter => {
                self.prefs.drag_length_counter = !self.prefs.drag_length_counter
            }
            PrefClick::ToggleMiniPreview => {
                self.prefs.mini_preview_corner = !self.prefs.mini_preview_corner
            }
            PrefClick::ToggleResumeLast => {
                self.prefs.resume_last_puzzle = !self.prefs.resume_last_puzzle
            }
            PrefClick::SetClockMode(m) => {
                self.prefs.clock_mode = m;
                refresh_kind = RefreshKind::FullClean;
            }
            PrefClick::SetTimerMode(m) => {
                self.prefs.timer_mode = m;
                self.prefs.show_timer = m != TimerMode::Off;
                refresh_kind = RefreshKind::FullClean;
            }
            PrefClick::ToggleShowBattery => {
                self.prefs.show_battery = !self.prefs.show_battery;
            }
            PrefClick::SetAutoSleep(m) => {
                self.prefs.auto_sleep = m;
            }
            PrefClick::SetRefreshCadence(r) => self.prefs.refresh_cadence = r,
            PrefClick::SetSleepScreen(s) => self.prefs.sleep_screen = s,
            PrefClick::OpenStats => {
                self.confirm_clear_history = false;
                self.pref_keypad = None;
                self.active_slider = None;
                self.screen = Screen::Statistics {
                    return_to_prefs: Some(return_to_puzzle),
                };
                self.mark_full_refresh(RefreshKind::FullClean);
                return;
            }
            PrefClick::ClearSolvedHistory => {
                if self.confirm_clear_history {
                    let active_ids: HashSet<String> =
                        self.puzzles.iter().map(|p| p.id.clone()).collect();
                    self.meta
                        .clear_solved_history_and_orphans(&self.data_dir, &active_ids);
                    self.stats.clear();
                    self.save_stats();
                    // Re-seed solved_ids strictly from still-solved puzzles currently on shelf
                    for (p, d) in self.puzzles.iter().zip(self.docs.iter()) {
                        if d.solved {
                            self.meta.mark_solved(&p.id);
                        }
                    }
                    self.save_meta();
                    self.confirm_clear_history = false;
                } else {
                    self.confirm_clear_history = true;
                }
                self.mark_full_refresh(RefreshKind::FullClean);
                return;
            }
            PrefClick::RestoreBuiltins => {
                self.flush_pending_doc(true);
                let return_id = return_to_puzzle
                    .and_then(|idx| self.puzzles.get(idx))
                    .map(|p| p.id.clone());
                self.meta.removed_builtin_ids.clear();
                self.reload_all_puzzles();
                let mapped_return = return_id
                    .and_then(|id| self.puzzles.iter().position(|p| p.id == id));
                self.screen = Screen::Preferences {
                    return_to_puzzle: mapped_return,
                };
                self.mark_full_refresh(RefreshKind::FullClean);
                return;
            }
            PrefClick::SetTopTap(a) => self.prefs.top_button_tap = a,
            PrefClick::SetTopDoubleTap(a) => self.prefs.top_button_double_tap = a,
            PrefClick::SetTopHold(a) => self.prefs.top_button_hold = a,
            PrefClick::SetBottomTap(a) => self.prefs.bottom_button_tap = a,
            PrefClick::SetBottomDoubleTap(a) => self.prefs.bottom_button_double_tap = a,
            PrefClick::SetBottomHold(a) => self.prefs.bottom_button_hold = a,
            PrefClick::SetRotationMode(mode) => {
                self.prefs.rotation_mode = mode;
                self.prefs.auto_rotate_180 = mode != RotationMode::Locked;
                refresh_kind = RefreshKind::FullClean;
            }
            PrefClick::ToggleSleepCover => {
                self.prefs.sleep_cover_enabled = !self.prefs.sleep_cover_enabled;
            }
            PrefClick::ToggleEdgeFrontlight => {
                self.prefs.edge_frontlight_swipe = !self.prefs.edge_frontlight_swipe;
            }
        }
        self.save_prefs();
        self.mark_full_refresh(refresh_kind);
    }

    pub fn render_if_needed(&mut self, renderer: &mut Renderer) -> Option<RefreshRequest> {
        let req = self.dirty.take()?;
        if !self.needs_recomposite {
            if self.needs_hover_refresh {
                self.needs_hover_refresh = false;
                if let Screen::Puzzle(idx) = self.screen {
                    if idx < self.puzzles.len() && self.prefs.hover_margin_ticks {
                        renderer.resize(self.screen_size);
                        renderer.set_theme(self.prefs.color_theme);
                        let layout = PuzzleLayout::compute_for(
                            &self.puzzles[idx],
                            self.prefs.design_style,
                            self.screen_size,
                        );
                        let next_cell = self
                            .hover_page
                            .and_then(|(x, y)| layout.page_to_cell(x, y));
                        renderer.update_hover_ticks_only(
                            &self.puzzles[idx],
                            &layout,
                            self.viewport,
                            self.rendered_hover_cell,
                            next_cell,
                            self.prefs.clue_zebra_bands,
                        );
                        self.rendered_hover_cell = next_cell;
                    }
                }
            }
            if self.needs_chrome_refresh {
                self.needs_chrome_refresh = false;
                if let Screen::Puzzle(idx) = self.screen {
                    if idx < self.puzzles.len() {
                        renderer.resize(self.screen_size);
                        renderer.set_theme(self.prefs.color_theme);
                        let layout = PuzzleLayout::compute_for(
                            &self.puzzles[idx],
                            self.prefs.design_style,
                            self.screen_size,
                        );
                        let raw_lock = self.is_hold_action_active(ButtonHoldAction::RawPencilLock);
                        let lean_peek = self.is_hold_action_active(ButtonHoldAction::LeanBackPeek);
                        let eff_vp = if lean_peek {
                            Viewport::default()
                        } else {
                            self.viewport
                        };
                        let clock_timer = self.format_puzzle_clock_timer(idx);
                        let bat = self.visible_battery();
                        self.last_rendered_clock_min = (self.prefs.clock_mode != ClockMode::Off)
                            .then(|| self.local_time.minute_key());
                        self.last_rendered_timer_min = (self.prefs.timer_mode != TimerMode::Off)
                            .then(|| self.docs[idx].elapsed_secs / 60);
                        self.last_rendered_timer_sec = (self.prefs.timer_mode
                            == TimerMode::LiveSeconds)
                            .then(|| self.docs[idx].elapsed_secs);
                        self.last_rendered_battery = bat;
                        renderer.render_puzzle_chrome_only(
                            &self.puzzles[idx],
                            &self.docs[idx],
                            &layout,
                            eff_vp,
                            raw_lock,
                            self.live_span_count,
                            clock_timer.as_deref(),
                            bat,
                        );
                    }
                }
            }
            if self.needs_frontlight_only {
                self.needs_frontlight_only = false;
                if self.frontlight_modal_open {
                    renderer.resize(self.screen_size);
                    renderer.set_theme(self.prefs.color_theme);
                    self.frontlight_hits = renderer.render_frontlight_modal(self.frontlight);
                }
            }
            if self.needs_text_input_only {
                self.needs_text_input_only = false;
                renderer.resize(self.screen_size);
                renderer.set_theme(self.prefs.color_theme);
                match self.screen {
                    Screen::Online => {
                        renderer.render_online_search_bar_only(
                            &self.browse_query,
                            self.browse_keyboard_open,
                        );
                    }
                    Screen::Folders => {
                        if let Some(prompt) = &self.folder_prompt {
                            let val = match prompt {
                                FolderPrompt::Creating { text }
                                | FolderPrompt::Renaming { text, .. } => text.as_str(),
                            };
                            renderer.render_folder_prompt_input_only(val);
                        }
                    }
                    _ => {}
                }
            }
            return Some(req);
        }
        self.needs_recomposite = false;
        self.needs_chrome_refresh = false;
        self.needs_hover_refresh = false;
        self.needs_frontlight_only = false;
        self.needs_text_input_only = false;
        self.rendered_hover_cell = None;
        renderer.resize(self.screen_size);
        renderer.set_theme(self.prefs.color_theme);

        match self.screen {
            Screen::Index => {
                self.clamp_index_page();
                let bat = self.visible_battery();
                self.last_rendered_battery = bat;
                self.index_hits = renderer.render_index_page(
                    &self.puzzles,
                    &self.docs,
                    &self.meta,
                    &self.prefs,
                    &self.local_query,
                    self.index_page,
                    self.local_filters_open,
                    self.local_keyboard_open,
                    self.keyboard_layer,
                    self.manage_mode,
                    &self.selected_ids,
                    &self.selected_folders,
                    bat,
                    self.manage_modal.as_ref(),
                );
            }
            Screen::Folders => {
                self.folders_hits = renderer.render_folders_page(
                    &self.puzzles,
                    &self.meta,
                    &self.local_query.folder,
                    self.local_query.status,
                    self.folders_page,
                    self.confirm_delete_folder.as_deref(),
                    self.folder_prompt.as_ref(),
                    self.keyboard_layer,
                );
            }
            Screen::Statistics { .. } => {
                self.stats_hits = renderer.render_stats_page(
                    &self.stats,
                    self.stats_scope,
                    &self.local_time,
                    &self.puzzles,
                    self.stats_history_page,
                    self.online_rx.is_some(),
                    self.online_status.as_deref(),
                );
            }
            Screen::Online => {
                self.online_hits = renderer.render_online_page(
                    &self.browse_query,
                    &self.browse_entries,
                    &self.puzzles,
                    &self.meta,
                    self.browse_total_pages,
                    self.browse_has_next,
                    self.browse_filters_open,
                    self.browse_keyboard_open,
                    self.keyboard_layer,
                    self.online_rx.is_some(),
                    self.online_status.as_deref(),
                );
            }
            Screen::Puzzle(idx) => {
                let layout = PuzzleLayout::compute_for(
                    &self.puzzles[idx],
                    self.prefs.design_style,
                    self.screen_size,
                );
                let raw_lock = self.is_hold_action_active(ButtonHoldAction::RawPencilLock);
                let lean_peek = self.is_hold_action_active(ButtonHoldAction::LeanBackPeek);
                let hide_peek = self.is_hold_action_active(ButtonHoldAction::HideNotesPeek);
                let clock_timer = self.format_puzzle_clock_timer(idx);
                let bat = self.visible_battery();
                self.last_rendered_clock_min = (self.prefs.clock_mode != ClockMode::Off)
                    .then(|| self.local_time.minute_key());
                self.last_rendered_timer_min = (self.prefs.timer_mode != TimerMode::Off)
                    .then(|| self.docs[idx].elapsed_secs / 60);
                self.last_rendered_timer_sec = (self.prefs.timer_mode == TimerMode::LiveSeconds)
                    .then(|| self.docs[idx].elapsed_secs);
                self.last_rendered_battery = bat;

                self.rendered_hover_cell = if self.prefs.hover_margin_ticks {
                    self.hover_page
                        .and_then(|(x, y)| layout.page_to_cell(x, y))
                } else {
                    None
                };
                self.menu_hits = renderer.render_puzzle_page(
                    &self.puzzles[idx],
                    &self.docs[idx],
                    &self.meta,
                    &layout,
                    self.viewport,
                    &self.prefs,
                    self.active_gesture.as_ref(),
                    self.hover_page,
                    raw_lock,
                    lean_peek,
                    hide_peek,
                    self.live_span_count,
                    clock_timer.as_deref(),
                    bat,
                    self.check_message.as_deref(),
                    self.menu_open,
                    self.menu_confirm_reset,
                    self.menu_confirm_remove,
                );
                self.puzzle_modal_hits.clear();
                if let Some(m) = &self.puzzle_modal {
                    renderer.render_manage_modal(
                        &self.puzzles,
                        &self.docs,
                        &self.meta,
                        m,
                        &mut self.puzzle_modal_hits,
                        self.screen_size.full_rect(),
                    );
                }
            }
            Screen::Preferences { .. } => {
                self.pref_hits = renderer.render_preferences_page(
                    &self.prefs,
                    &self.meta,
                    self.stats.records.len(),
                    self.prefs_tab,
                    self.confirm_clear_history,
                    self.settings_reset_modal,
                    self.pref_keypad.as_ref(),
                    self.rotation_note.as_deref(),
                );
            }
        }
        if self.frontlight_modal_open {
            self.frontlight_hits = renderer.render_frontlight_modal(self.frontlight);
        } else {
            self.frontlight_hits.clear();
        }
        Some(req)
    }

    pub fn desktop_window_title(&self) -> String {
        let style = self.prefs.design_style.label();
        let theme = self.prefs.color_theme.label();
        let orient = if self.screen_size.is_landscape() { "Landscape" } else { "Portrait" };
        match self.screen {
            Screen::Index => format!(
                "Nonograms ({} puzzle{}) [{} · {} · {}]  |  Q/W: Page  1/2/3: Style  C: Color  T: Rotate",
                self.puzzles.len(),
                if self.puzzles.len() == 1 { "" } else { "s" },
                style,
                theme,
                orient,
            ),
            Screen::Folders => format!("Folders [{} · {}]  |  T: Rotate", theme, orient),
            Screen::Statistics { .. } => format!("Statistics [{} · {}]  |  T: Rotate", theme, orient),
            Screen::Online => format!(
                "Browse Online [{} · {} · {}]  |  Type keyword, @author, #ID, or URL + Enter",
                self.browse_query.source.short_name(),
                theme,
                orient,
            ),
            Screen::Preferences { .. } => format!(
                "Settings [{} · {} · {}]  |  1/2/3: Style  C: Color  T: Rotate",
                style, theme, orient
            ),
            Screen::Puzzle(idx) => {
                let p = &self.puzzles[idx];
                format!(
                    "#{} ({}×{}) [{} · {} · {}]  |  LMB: Pencil  RMB: {}  Shift+LMB: {}  Q/W: {}/{}  T: Rotate",
                    p.number,
                    p.width,
                    p.height,
                    style,
                    theme,
                    orient,
                    self.prefs.thumb_action.label(),
                    self.prefs.tail_action.label(),
                    self.prefs.top_button_tap.label(),
                    self.prefs.bottom_button_tap.label(),
                )
            }
        }
    }

    pub fn page_size(&self) -> (u32, u32) {
        (self.screen_size.w, self.screen_size.h)
    }
}

fn load_all_puzzles_and_docs(
    data_dir: &std::path::Path,
    meta: &mut LibraryMeta,
    legacy_style: DesignStyle,
) -> (Vec<Puzzle>, Vec<PuzzleDoc>) {
    let mut puzzles: Vec<Puzzle> = starter_folio()
        .into_iter()
        .filter(|p| !meta.removed_builtin_ids.contains(&p.id))
        .collect();
    let start_num = puzzles.len() as u32 + 1;
    let downloaded = load_local_library(data_dir, start_num);
    puzzles.extend(downloaded);

    // Ensure clean sequential numbering
    for (i, p) in puzzles.iter_mut().enumerate() {
        p.number = i as u32 + 1;
    }

    let docs: Vec<PuzzleDoc> = puzzles
        .iter()
        .map(|p| {
            let path = data_dir.join("sheets").join(format!("{}.json", p.id));
            let mut doc = PuzzleDoc::load_or_new(&path, &p.id, p.width, p.height);
            doc.ensure_grid_space(p, legacy_style);
            doc.solved = p.is_grid_solved(&doc.cells);
            if doc.solved {
                doc.solved_recorded = true;
                meta.mark_solved(&p.id);
            }
            doc
        })
        .collect();

    (puzzles, docs)
}

fn max_refresh(a: RefreshKind, b: RefreshKind) -> RefreshKind {
    match (a, b) {
        (RefreshKind::FullClean, _) | (_, RefreshKind::FullClean) => RefreshKind::FullClean,
        (RefreshKind::CleanPartial, _) | (_, RefreshKind::CleanPartial) => {
            RefreshKind::CleanPartial
        }
        _ => RefreshKind::FastMono,
    }
}

#[cfg(test)]
mod runtime_regression_tests {
    use super::*;
    use crate::prefs::{ButtonDoubleTapAction, ButtonTapAction, StylusAction};

    #[test]
    fn redraw_fastpaths_sticky_preview_restore_and_overlay_escape() {
        let tmp = std::env::temp_dir().join("sumi_test_app_runtime_regressions");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let mut app = SumiApp::new(tmp.clone());
        let mut renderer = Renderer::new();

        // 1. Erase over empty area on pen-up produces zero redraw & doesn't bump moves_since_full_clean
        app.open_puzzle(1);
        let _ = app.render_if_needed(&mut renderer);
        app.prefs.tail_action = StylusAction::Erase;
        let lay = PuzzleLayout::compute_for(&app.puzzles[1], app.prefs.design_style, ScreenSize::PORTRAIT);
        let (cx, cy) = lay.cell_center(0, 0);
        let moves_before = app.moves_since_full_clean;
        app.on_pen_down(cx, cy, 0.7, false, true, &mut renderer);
        app.on_pen_up();
        assert!(
            app.render_if_needed(&mut renderer).is_none(),
            "empty erase must not trigger a full-screen redraw on pen-up"
        );
        assert_eq!(app.moves_since_full_clean, moves_before);

        // FillBlack on a cell blits cleanly during drag and does NOT trigger a redundant full redraw on pen-up
        app.prefs.tail_action = StylusAction::FillBlack;
        app.on_pen_down(cx, cy, 0.7, false, true, &mut renderer);
        let down_req = app.render_if_needed(&mut renderer);
        assert!(down_req.is_some());
        assert_eq!(down_req.unwrap().kind, RefreshKind::CleanPartial);
        app.on_pen_up();
        assert!(
            app.render_if_needed(&mut renderer).is_none(),
            "FillBlack pen-up must not force a redundant full redraw"
        );

        // 2. Zoomed sticky-clue mini-preview corner is covered in dirty refresh rect
        app.viewport = Viewport {
            zoom: 2.5,
            pan_x: lay.grid_rect.x0 as f32 + 120.0,
            pan_y: lay.grid_rect.y0 as f32 + 120.0,
        };
        let _ = app.render_if_needed(&mut renderer);
        let (sl, st, _, _, _) =
            Renderer::sticky_clue_strips(&app.puzzles[1], &lay, app.viewport, lay.body_clip());
        let left_r = sl.unwrap();
        let top_r = st.unwrap();
        let (vis_x, vis_y) = (0..app.puzzles[1].height)
            .flat_map(|r| (0..app.puzzles[1].width).map(move |c| (r, c)))
            .filter(|&(r, c)| app.docs[1].cell(r, c) == crate::puzzle::CellState::Empty)
            .map(|(r, c)| {
                let (cx, cy) = lay.cell_center(r, c);
                app.viewport.page_to_screen(cx, cy, lay.header_h)
            })
            .find(|&(sx, sy)| {
                sx > left_r.x1 as f32 + 8.0
                    && sx < 1220.0
                    && sy > top_r.y1 as f32 + 8.0
                    && sy < 1620.0
            })
            .expect("should find an empty visible cell outside sticky strips");
        app.on_pen_down(vis_x, vis_y, 0.8, false, true, &mut renderer);
        let sticky_req = app
            .render_if_needed(&mut renderer)
            .expect("filling zoomed cell should produce dirty rect");
        let covers_corner = |r: PixelRect| r.x0 <= left_r.x0 + 4 && r.y0 <= top_r.y0 + 4;
        assert!(
            covers_corner(sticky_req.rect)
                || sticky_req.extra_rect.is_some_and(covers_corner),
            "dirty refresh {:?} must cover sticky mini-preview corner ({:?}, {:?})",
            sticky_req,
            left_r,
            top_r
        );
        app.on_pen_up();
        app.viewport.reset();

        // 3. RestoreBuiltins from in-puzzle Settings remaps return_to_puzzle by ID
        let target_id = app.puzzles[2].id.clone();
        app.meta.removed_builtin_ids.insert(app.puzzles[0].id.clone());
        app.reload_all_puzzles();
        let idx_before = app.puzzles.iter().position(|p| p.id == target_id).unwrap();
        app.open_puzzle(idx_before);
        app.screen = Screen::Preferences {
            return_to_puzzle: Some(idx_before),
        };
        app.handle_pref_click(PrefClick::RestoreBuiltins, Some(idx_before));
        match app.screen {
            Screen::Preferences {
                return_to_puzzle: Some(remapped),
            } => assert_eq!(app.puzzles[remapped].id, target_id),
            other => panic!("expected remapped Preferences screen, got {:?}", other),
        }

        // 4. Overlay modal guards, Escape hygiene, partial search-bar repaint, and dynamic title
        app.screen = Screen::Index;
        app.local_filters_open = true;
        assert!(app.is_modal_or_menu_open());
        app.prefs.top_button_tap = ButtonTapAction::Undo;
        app.prefs.top_button_double_tap = ButtonDoubleTapAction::Disabled;
        app.on_button_down(PhysicalButton::Top, 100);
        app.on_button_up(PhysicalButton::Top, 140);
        assert!(!app.local_filters_open);

        app.manage_mode = true;
        app.selected_folders.insert("Starter Folio".into());
        app.handle_escape();
        assert!(!app.manage_mode);
        assert!(app.selected_folders.is_empty());

        app.screen = Screen::Online;
        app.browse_filters_open = true;
        app.online_status = Some("Testing".into());
        assert!(app.is_modal_or_menu_open());
        app.handle_escape();
        assert!(!app.browse_filters_open);
        assert_eq!(app.screen, Screen::Online);

        app.browse_keyboard_open = true;
        app.keyboard_layer = KeyboardLayer::Lower;
        let _ = app.render_if_needed(&mut renderer);
        app.handle_online_click(OnlineClick::KeyChar('a'));
        let kb_req = app
            .render_if_needed(&mut renderer)
            .expect("typing first char in online search should repaint search bar");
        assert_eq!(kb_req.kind, RefreshKind::FastMono);
        assert!(
            kb_req.rect.height() < 160,
            "online search typing should repaint only search bar, got {:?}",
            kb_req.rect
        );
        app.handle_online_click(OnlineClick::KeyChar('b'));
        assert!(app.needs_text_input_only);
        let kb_req2 = app
            .render_if_needed(&mut renderer)
            .expect("typing second char in online search should use text-input-only fast path");
        assert_eq!(kb_req2.kind, RefreshKind::FastMono);
        assert!(kb_req2.rect.height() < 160);

        app.handle_escape(); // closes keyboard
        app.handle_escape(); // exits Online and clears online_status
        assert_eq!(app.screen, Screen::Index);
        assert!(app.online_status.is_none());

        app.screen = Screen::Folders;
        app.folder_prompt = Some(FolderPrompt::Creating { text: "A".into() });
        app.folder_prompt_return_index = true;
        app.handle_escape();
        assert!(app.folder_prompt.is_none());
        assert_eq!(app.screen, Screen::Index);

        app.open_puzzle(0);
        app.prefs.top_button_tap = ButtonTapAction::ToggleTrial;
        app.prefs.bottom_button_tap = ButtonTapAction::ResetZoom;
        let title = app.desktop_window_title();
        assert!(title.contains("Trial") && title.contains("Reset Zoom"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn trial_commit_online_progress_kb_sync_and_folder_delete() {
        use crate::puzzle::CellState;
        use std::sync::mpsc;

        let tmp = std::env::temp_dir().join("sumi_test_trial_online_folder");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let mut app = SumiApp::new(tmp.clone());
        let mut renderer = Renderer::new();

        // 1. Physical button ToggleTrial commit calls update_solved_state(idx)
        app.open_puzzle(0);
        let p0_id = app.puzzles[0].id.clone();
        let sol = app.puzzles[0].solution.clone();
        app.docs[0].start_trial();
        for (i, &filled) in sol.iter().enumerate() {
            if filled {
                app.docs[0].cells[i] = CellState::TrialFilled;
            }
        }
        assert!(!app.docs[0].solved);
        app.prefs.top_button_tap = ButtonTapAction::ToggleTrial;
        app.prefs.top_button_double_tap = ButtonDoubleTapAction::Disabled;
        app.on_button_down(PhysicalButton::Top, 100);
        app.on_button_up(PhysicalButton::Top, 140);
        assert!(app.docs[0].solved);
        assert!(app.meta.is_solved(&p0_id));
        assert!(app.doc_dirty_since_ms.is_none());
        let sheet_path = tmp.join("sheets").join(format!("{}.json", p0_id));
        assert!(sheet_path.exists());
        assert!(crate::backup_path(&sheet_path).exists());

        // 2. OnlineEvent::Progress refreshes with CleanPartial (not flashing FullClean)
        app.screen = Screen::Online;
        let _ = app.render_if_needed(&mut renderer);
        let (tx, rx) = mpsc::channel();
        app.online_rx = Some(rx);
        tx.send(OnlineEvent::Progress("Searching...".into())).unwrap();
        app.poll_online_events();
        let prog_req = app
            .render_if_needed(&mut renderer)
            .expect("online progress should schedule refresh");
        assert_eq!(prog_req.kind, RefreshKind::CleanPartial);
        app.online_rx = None;

        // 3. Typing '#1' in Browse Online with keyboard open refreshes both search bar and keyboard
        app.browse_keyboard_open = true;
        app.browse_query.search_text.clear();
        let _ = app.render_if_needed(&mut renderer);
        app.handle_online_click(OnlineClick::KeyChar('#'));
        let _ = app.render_if_needed(&mut renderer);
        app.handle_online_click(OnlineClick::KeyChar('1'));
        let req_direct = app
            .render_if_needed(&mut renderer)
            .expect("switching to direct import label should refresh");
        assert!(
            req_direct.extra_rect.is_some() || req_direct.rect.y1 >= app.keyboard_refresh_rect().y1,
            "keyboard submit label sync should include keyboard rect, got {:?}",
            req_direct
        );

        // 4. ModalDeleteFolderAll clears stale disk_folder on remaining puzzles
        app.screen = Screen::Index;
        let fname = "OldPack".to_string();
        app.meta.folders.push(fname.clone());
        app.puzzles[0].disk_folder = Some(fname.clone());
        // Keep puzzle[0] out of meta.folder_of so it survives loop and exercises disk_folder cleanup
        app.manage_modal = Some(ManageModal::FolderActions {
            name: fname.clone(),
            count: 0,
            confirm_delete_all: true,
        });
        app.handle_index_click(IndexClick::ModalDeleteFolderAll(fname));
        assert!(app.puzzles[0].disk_folder.is_none());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
