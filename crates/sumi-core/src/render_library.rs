use crate::history::PuzzleDoc;
use crate::layout::PixelRect;
use crate::library::{
    build_library_items, folder_summary, FolderFilter, LibraryItem, LibraryMeta, LocalQuery,
    LocalSortOrder, LocalStatusFilter,
};
use crate::online::{DifficultyFilter, QualityFilter, SizeFilter};
use crate::prefs::{DesignStyle, Preferences};
use crate::puzzle::Puzzle;
use crate::render::{
    truncate_label, truncate_tail, FoldersClick, FontFace, HitRegion, IndexClick, KeyboardLayer,
    Renderer, INK_WHITE,
};
use crate::stats::{format_duration_exact, BatteryStatus};
use std::collections::HashSet;

/// Active modal state overlaid cleanly over the Index (or Puzzle) screen for item management.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManageModal {
    /// Action menu for one puzzle (`idx` in `app.puzzles`): Open, Info, Pin, Move, Reset, Remove.
    PuzzleActions {
        idx: usize,
        confirm_reset: bool,
        confirm_remove: bool,
    },
    /// Action menu for one folder on the Home shelf: Open, Rename, Pin, Delete (keep or delete contents).
    FolderActions {
        name: String,
        count: usize,
        confirm_delete_all: bool,
    },
    /// Pick a destination folder for puzzle `idx` (paginated when > 7 folders exist).
    FolderPicker { idx: usize, page: usize },
    /// Explicit spoiler-safe metadata & title card for puzzle `idx`.
    PuzzleInfo { idx: usize },
    /// Celebration card shown the moment a puzzle is completed!
    PuzzleSolved { idx: usize, new_best: bool },
    /// Bulk action menu for 2+ selected puzzles and/or folders in Manage Mode.
    BulkActions {
        puzzle_count: usize,
        folder_count: usize,
        confirm_reset: bool,
        confirm_remove: bool,
    },
    /// Pick a destination folder for all selected puzzles in Manage Mode (paginated when > 7 folders).
    BulkFolderPicker { count: usize, page: usize },
}

/// Active folder text-entry prompt on the Folders screen (Create or Rename).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderPrompt {
    Creating { text: String },
    Renaming { old_name: String, text: String },
}

impl Renderer {
    // =========================================================================
    // INDEX SCREEN (ALL 3 STYLES + FULL LOCAL FILTERS + MANAGE MODE + MODALS)
    // =========================================================================

    #[allow(clippy::too_many_arguments)]
    pub fn render_index_page(
        &mut self,
        puzzles: &[Puzzle],
        docs: &[PuzzleDoc],
        meta: &LibraryMeta,
        prefs: &Preferences,
        query: &LocalQuery,
        page: usize,
        filters_open: bool,
        search_keyboard_open: bool,
        keyboard_layer: KeyboardLayer,
        manage_mode: bool,
        selected_ids: &HashSet<String>,
        selected_folders: &HashSet<String>,
        battery: Option<BatteryStatus>,
        modal: Option<&ManageModal>,
    ) -> Vec<HitRegion<IndexClick>> {
        self.clear_paper();
        let t = self.theme;
        let full = self.full_rect();
        let sw = self.width as i32;
        let sh = self.height as i32;
        let landscape = self.is_landscape();
        let items = build_library_items(puzzles, docs, meta, query);
        let mut hits = Vec::new();

        // 1. Style-specific top header bar (with < Library breadcrumb inside folders + optional battery badge)
        let header_bottom = match prefs.design_style {
            DesignStyle::Instrument => self.render_index_hdr_instrument(
                puzzles,
                docs,
                meta,
                query,
                filters_open,
                manage_mode,
                battery,
                &mut hits,
                full,
            ),
            DesignStyle::Paperback => self.render_index_hdr_paperback(
                puzzles,
                docs,
                meta,
                query,
                filters_open,
                manage_mode,
                battery,
                &mut hits,
                full,
            ),
            DesignStyle::Pocket => self.render_index_hdr_pocket(
                puzzles,
                docs,
                meta,
                query,
                filters_open,
                manage_mode,
                battery,
                &mut hits,
                full,
            ),
        };

        // 2. Optional Manage banner / Local Filter panel / Active filter summary strip
        let mut content_top = header_bottom + 14;
        if filters_open {
            content_top = self.render_local_filter_panel(
                query,
                header_bottom + 10,
                search_keyboard_open,
                &mut hits,
                full,
            );
        } else if manage_mode {
            // Multi-select Manage Bar (supports folders and puzzles)
            let bar = PixelRect::from_xywh(36, header_bottom + 10, sw - 72, 66);
            self.fill_rect(bar, t.seg_active, full);
            let p_n = selected_ids.len();
            let f_n = selected_folders.len();
            let sel_n = p_n + f_n;
            let count_lbl = match (f_n, p_n) {
                (0, 0) => "Tap folders or puzzles to select".to_string(),
                (f, 0) => format!("{} folder{} selected", f, if f == 1 { "" } else { "s" }),
                (0, p) => format!("{} puzzle{} selected", p, if p == 1 { "" } else { "s" }),
                (f, p) => format!("{} folder{}, {} puzzle{}", f, if f == 1 { "" } else { "s" }, p, if p == 1 { "" } else { "s" }),
            };
            let count_right = (bar.x1 - 116 - 196 - 158 - 146 - 16).max(bar.x0 + 80);
            let count_fit = self.fit_text_width(
                FontFace::Bold,
                22.0,
                &count_lbl,
                (count_right - (bar.x0 + 22)) as f32,
            );
            let count_clip = PixelRect::new(bar.x0 + 22, bar.y0, count_right, bar.y1).intersect(full);
            self.draw_text(
                FontFace::Bold,
                22.0,
                &count_fit,
                (bar.x0 + 22) as f32,
                (bar.y0 + 41) as f32,
                INK_WHITE,
                count_clip,
            );

            // Right-aligned finger-sized bulk buttons: + Folder | Select Page | Actions (N) | Done
            let done_r = PixelRect::from_xywh(bar.x1 - 116, bar.y0 + 7, 106, 52);
            self.fill_rect(done_r, t.paper, full);
            self.draw_text_centered(
                FontFace::Bold,
                21.0,
                "Done",
                (done_r.x0 + done_r.x1) as f32 * 0.5,
                (done_r.y0 + done_r.y1) as f32 * 0.5,
                t.ink,
                full,
            );
            hits.push(HitRegion {
                rect: done_r,
                id: IndexClick::ManageDone,
            });

            let act_r = PixelRect::from_xywh(done_r.x0 - 196, bar.y0 + 7, 186, 52);
            let act_lbl = if sel_n > 0 {
                format!("Actions ({})", sel_n)
            } else {
                "Actions".to_string()
            };
            self.fill_rect(act_r, if sel_n > 0 { t.accent } else { t.muted }, full);
            self.draw_text_centered(
                FontFace::Bold,
                20.0,
                &act_lbl,
                (act_r.x0 + act_r.x1) as f32 * 0.5,
                (act_r.y0 + act_r.y1) as f32 * 0.5,
                INK_WHITE,
                full,
            );
            if sel_n > 0 {
                hits.push(HitRegion {
                    rect: act_r,
                    id: IndexClick::ManageOpenActions,
                });
            }

            let all_r = PixelRect::from_xywh(act_r.x0 - 158, bar.y0 + 7, 148, 52);
            self.stroke_rect(all_r, 2, INK_WHITE, full);
            self.draw_text_centered(
                FontFace::SemiBold,
                19.0,
                "Select Page",
                (all_r.x0 + all_r.x1) as f32 * 0.5,
                (all_r.y0 + all_r.y1) as f32 * 0.5,
                INK_WHITE,
                full,
            );
            hits.push(HitRegion {
                rect: all_r,
                id: IndexClick::ManageSelectAllPage,
            });

            let new_f_r = PixelRect::from_xywh(all_r.x0 - 146, bar.y0 + 7, 136, 52);
            self.stroke_rect(new_f_r, 2, INK_WHITE, full);
            self.draw_text_centered(
                FontFace::SemiBold,
                19.0,
                "+ Folder",
                (new_f_r.x0 + new_f_r.x1) as f32 * 0.5,
                (new_f_r.y0 + new_f_r.y1) as f32 * 0.5,
                INK_WHITE,
                full,
            );
            hits.push(HitRegion {
                rect: new_f_r,
                id: IndexClick::ManageNewFolder,
            });

            content_top = bar.y1 + 14;
        } else if query.has_non_folder_filters() || query.sort != LocalSortOrder::AddedAsc {
            let strip = PixelRect::from_xywh(36, header_bottom + 10, sw - 72, 40);
            self.fill_rect(strip, t.zebra, full);
            self.stroke_rect(strip, 1, t.light_rule, full);
            self.draw_text(
                FontFace::Medium,
                19.0,
                &truncate_label(&query.summary_line(), if landscape { 128 } else { 96 }),
                50.0,
                (strip.y0 + 27) as f32,
                t.ink,
                strip,
            );
            hits.push(HitRegion {
                rect: strip,
                id: IndexClick::ToggleLocalFilters,
            });
            content_top = strip.y1 + 12;
        }

        // 3. Shelf grid (Folders + unfiled puzzles at root; puzzles inside folders/search)
        let kb_top = self.keyboard_top_y();
        let bottom_limit = if search_keyboard_open {
            kb_top - 6
        } else {
            sh - 88
        };

        let per_page = if landscape {
            8usize // Clean 4×2 horizontal grid across all 3 styles in Landscape!
        } else {
            match prefs.design_style {
                DesignStyle::Instrument => 8usize,
                DesignStyle::Paperback | DesignStyle::Pocket => 9usize,
            }
        };
        let total_pages = items.len().max(1).div_ceil(per_page);
        let cur_page = page.min(total_pages - 1);
        let start = cur_page * per_page;
        let slice = &items[start..(start + per_page).min(items.len())];

        let grid_clip = PixelRect::new(0, content_top, sw, bottom_limit);
        if slice.is_empty() {
            let empty_msg = match &query.folder {
                FolderFilter::Named(_) if !query.has_non_folder_filters() => {
                    "This folder is empty. Tap Manage or Browse Online to add puzzles."
                }
                _ => "No puzzles match these filters.",
            };
            self.draw_text_centered(
                FontFace::Medium,
                25.0,
                empty_msg,
                sw as f32 * 0.5,
                ((content_top + bottom_limit) / 2) as f32,
                t.muted,
                grid_clip,
            );
        } else {
            match prefs.design_style {
                DesignStyle::Instrument => self.render_cards_instrument(
                    puzzles,
                    docs,
                    meta,
                    slice,
                    content_top,
                    bottom_limit,
                    manage_mode,
                    selected_ids,
                    selected_folders,
                    &mut hits,
                    grid_clip,
                ),
                DesignStyle::Paperback => self.render_cards_paperback(
                    puzzles,
                    docs,
                    meta,
                    slice,
                    content_top,
                    bottom_limit,
                    manage_mode,
                    selected_ids,
                    selected_folders,
                    &mut hits,
                    grid_clip,
                ),
                DesignStyle::Pocket => self.render_cards_pocket(
                    puzzles,
                    docs,
                    meta,
                    slice,
                    content_top,
                    bottom_limit,
                    manage_mode,
                    selected_ids,
                    selected_folders,
                    &mut hits,
                    grid_clip,
                ),
            }
        }

        // 4. Either local search keyboard OR pagination bar
        if search_keyboard_open {
            self.render_keyboard(
                kb_top,
                false,
                keyboard_layer,
                "Done",
                IndexClick::LocalKeyChar,
                IndexClick::ClearLocalSearch,
                IndexClick::LocalKeyToggleShift,
                None,
                IndexClick::LocalKeyBackspace,
                IndexClick::LocalKeyHide,
                IndexClick::ApplyLocalFilters,
                &mut hits,
                full,
            );
        } else {
            self.render_index_pagination(cur_page, total_pages, items.len(), &mut hits, full);
        }

        // 5. Manage / Move-to-Folder Modal overlay (captures all clicks when open!)
        if let Some(m) = modal {
            hits.clear();
            self.render_manage_modal(puzzles, docs, meta, m, &mut hits, full);
        }

        hits
    }

    /// Computes `(solved, total)` for the currently visible folder or whole library.
    fn header_solved_counts(
        puzzles: &[Puzzle],
        docs: &[PuzzleDoc],
        meta: &LibraryMeta,
        folder: &FolderFilter,
    ) -> (usize, usize) {
        match folder {
            FolderFilter::All => (docs.iter().filter(|d| d.solved).count(), puzzles.len()),
            FolderFilter::Unsorted => {
                let mut total = 0;
                let mut solved = 0;
                for (i, p) in puzzles.iter().enumerate() {
                    if meta.folder_of(p).is_none() {
                        total += 1;
                        if docs[i].solved {
                            solved += 1;
                        }
                    }
                }
                (solved, total)
            }
            FolderFilter::Named(name) => {
                let (total, solved, _, _) = folder_summary(name, puzzles, docs, meta);
                (solved, total)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_index_hdr_instrument(
        &mut self,
        puzzles: &[Puzzle],
        docs: &[PuzzleDoc],
        meta: &LibraryMeta,
        query: &LocalQuery,
        filters_open: bool,
        manage_mode: bool,
        battery: Option<BatteryStatus>,
        hits: &mut Vec<HitRegion<IndexClick>>,
        clip: PixelRect,
    ) -> i32 {
        let t = self.theme;
        let sw = self.width as i32;
        let landscape = self.is_landscape();
        let (solved, total) = Self::header_solved_counts(puzzles, docs, meta, &query.folder);

        let mut title_x = 36.0f32;
        if query.folder != FolderFilter::All {
            let back_r = PixelRect::from_xywh(16, 12, 168, 60);
            self.draw_back_chevron(30.0, 42.0, t.ink, clip);
            self.draw_text(FontFace::SemiBold, 25.0, "Library", 52.0, 51.0, t.ink, clip);
            self.draw_vline(188, 18, 66, 2, t.light_rule, clip);
            hits.push(HitRegion {
                rect: back_r,
                id: IndexClick::ExitFolder,
            });
            title_x = 208.0;
        }

        let max_ch = if landscape {
            if query.folder == FolderFilter::All { 18 } else { 15 }
        } else if query.folder == FolderFilter::All {
            20
        } else {
            16
        };
        let raw_heading = match &query.folder {
            FolderFilter::All => "Nonograms".to_string(),
            FolderFilter::Unsorted => "Unsorted".to_string(),
            FolderFilter::Named(n) => truncate_label(n, max_ch),
        };
        let count_str = format!("{}/{}", solved, total);
        let count_w = self.measure_text(FontFace::SemiBold, 24.0, &count_str);

        if landscape {
            let bar_x = self.draw_index_landscape_single_bar(
                15,
                54,
                2,
                filters_open,
                manage_mode,
                query.has_non_folder_filters(),
                hits,
                clip,
            );
            let max_right = bar_x - 16;
            let max_heading_w = (max_right as f32 - title_x - 16.0 - count_w).max(60.0);
            let heading = self.fit_text_width(FontFace::Bold, 34.0, &raw_heading, max_heading_w);
            let tw = self.measure_text(FontFace::Bold, 34.0, &heading);
            let title_clip = PixelRect::new(0, 0, max_right, 82).intersect(clip);
            self.draw_text(FontFace::Bold, 34.0, &heading, title_x, 54.0, t.ink, title_clip);
            self.draw_text(
                FontFace::SemiBold,
                24.0,
                &count_str,
                title_x + tw + 16.0,
                54.0,
                if solved > 0 { t.accent } else { t.muted },
                title_clip,
            );
            if let Some(bat) = battery {
                if bar_x - (title_x + tw + 16.0 + count_w + 16.0) as i32 >= 110 {
                    self.draw_battery_badge(bar_x - 20, 42.0, bat, clip);
                }
            }
            self.draw_hline(0, sw, 82, 2, t.ink, clip);
            84
        } else {
            let util_x = self.draw_index_top_utility_buttons(14, 56, 2, hits, clip);
            let right_edge = if let Some(bat) = battery {
                self.draw_battery_badge(util_x - 20, 42.0, bat, clip) - 16
            } else {
                util_x - 16
            };
            let max_heading_w = (right_edge as f32 - title_x - 16.0 - count_w).max(60.0);
            let heading = self.fit_text_width(FontFace::Bold, 34.0, &raw_heading, max_heading_w);
            let tw = self.measure_text(FontFace::Bold, 34.0, &heading);
            let title_clip = PixelRect::new(0, 0, right_edge.max(0), 82).intersect(clip);
            self.draw_text(FontFace::Bold, 34.0, &heading, title_x, 54.0, t.ink, title_clip);
            self.draw_text(
                FontFace::SemiBold,
                24.0,
                &count_str,
                title_x + tw + 16.0,
                54.0,
                if solved > 0 { t.accent } else { t.muted },
                title_clip,
            );
            self.draw_index_toolbar_strip(
                86,
                60,
                2,
                filters_open,
                manage_mode,
                query.has_non_folder_filters(),
                hits,
                clip,
            );
            self.draw_hline(0, sw, 160, 2, t.ink, clip);
            162
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_index_hdr_paperback(
        &mut self,
        puzzles: &[Puzzle],
        docs: &[PuzzleDoc],
        meta: &LibraryMeta,
        query: &LocalQuery,
        filters_open: bool,
        manage_mode: bool,
        battery: Option<BatteryStatus>,
        hits: &mut Vec<HitRegion<IndexClick>>,
        clip: PixelRect,
    ) -> i32 {
        let t = self.theme;
        let sw = self.width as i32;
        let landscape = self.is_landscape();
        let (solved, total) = Self::header_solved_counts(puzzles, docs, meta, &query.folder);

        let mut title_x = 36.0f32;
        if query.folder != FolderFilter::All {
            let back_r = PixelRect::from_xywh(16, 12, 168, 60);
            self.draw_back_chevron(30.0, 44.0, t.ink, clip);
            self.draw_text(FontFace::SemiBold, 25.0, "Library", 52.0, 53.0, t.ink, clip);
            self.draw_vline(188, 18, 66, 2, t.light_rule, clip);
            hits.push(HitRegion {
                rect: back_r,
                id: IndexClick::ExitFolder,
            });
            title_x = 208.0;
        }

        let raw_heading = match &query.folder {
            FolderFilter::All => "Book 01".to_string(),
            FolderFilter::Unsorted => "Unsorted".to_string(),
            FolderFilter::Named(n) => truncate_label(n, 16),
        };
        let done_str = format!("{}/{} done", solved, total);
        let done_w = self.measure_text(FontFace::Medium, 23.0, &done_str);

        if landscape {
            let bar_x = self.draw_index_landscape_single_bar(
                15,
                54,
                2,
                filters_open,
                manage_mode,
                query.has_non_folder_filters(),
                hits,
                clip,
            );
            let max_right = bar_x - 16;
            let max_heading_w = (max_right as f32 - title_x - 18.0 - done_w).max(60.0);
            let heading = self.fit_text_width(FontFace::Bold, 36.0, &raw_heading, max_heading_w);
            let tw = self.measure_text(FontFace::Bold, 36.0, &heading);
            let title_clip = PixelRect::new(0, 0, max_right, 82).intersect(clip);
            self.draw_text(FontFace::Bold, 36.0, &heading, title_x, 56.0, t.ink, title_clip);
            self.draw_text(
                FontFace::Medium,
                23.0,
                &done_str,
                title_x + tw + 18.0,
                55.0,
                if solved > 0 { t.accent } else { t.muted },
                title_clip,
            );
            if let Some(bat) = battery {
                if bar_x - (title_x + tw + 18.0 + done_w + 16.0) as i32 >= 110 {
                    self.draw_battery_badge(bar_x - 20, 42.0, bat, clip);
                }
            }
            self.draw_hline(36, sw - 36, 82, 2, t.ink, clip);
            84
        } else {
            let util_x = self.draw_index_top_utility_buttons(16, 56, 2, hits, clip);
            let right_edge = if let Some(bat) = battery {
                self.draw_battery_badge(util_x - 20, 44.0, bat, clip) - 16
            } else {
                util_x - 16
            };
            let max_heading_w = (right_edge as f32 - title_x - 18.0 - done_w).max(60.0);
            let heading = self.fit_text_width(FontFace::Bold, 36.0, &raw_heading, max_heading_w);
            let tw = self.measure_text(FontFace::Bold, 36.0, &heading);
            let title_clip = PixelRect::new(0, 0, right_edge.max(0), 82).intersect(clip);
            self.draw_text(FontFace::Bold, 36.0, &heading, title_x, 56.0, t.ink, title_clip);
            self.draw_text(
                FontFace::Medium,
                23.0,
                &done_str,
                title_x + tw + 18.0,
                55.0,
                if solved > 0 { t.accent } else { t.muted },
                title_clip,
            );
            self.draw_index_toolbar_strip(
                88,
                60,
                2,
                filters_open,
                manage_mode,
                query.has_non_folder_filters(),
                hits,
                clip,
            );
            self.draw_hline(36, sw - 36, 162, 2, t.ink, clip);
            164
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_index_hdr_pocket(
        &mut self,
        puzzles: &[Puzzle],
        docs: &[PuzzleDoc],
        meta: &LibraryMeta,
        query: &LocalQuery,
        filters_open: bool,
        manage_mode: bool,
        battery: Option<BatteryStatus>,
        hits: &mut Vec<HitRegion<IndexClick>>,
        clip: PixelRect,
    ) -> i32 {
        let t = self.theme;
        let sw = self.width as i32;
        let landscape = self.is_landscape();
        let (solved, total) = Self::header_solved_counts(puzzles, docs, meta, &query.folder);

        let mut banner_x = 36;
        if query.folder != FolderFilter::All {
            let back_r = PixelRect::from_xywh(36, 15, 134, 54);
            self.stroke_rect(back_r, 3, t.ink, clip);
            self.draw_back_chevron(52.0, 42.0, t.ink, clip);
            self.draw_text(FontFace::Bold, 21.0, "BACK", 76.0, 50.0, t.ink, clip);
            hits.push(HitRegion {
                rect: back_r,
                id: IndexClick::ExitFolder,
            });
            banner_x = 182;
        }

        let raw_heading = match &query.folder {
            FolderFilter::All => "VOL. 01".to_string(),
            FolderFilter::Unsorted => "UNSORTED".to_string(),
            FolderFilter::Named(n) => n.to_uppercase(),
        };
        let banner = PixelRect::from_xywh(banner_x, 15, 224, 54);
        self.fill_rect(banner, t.seg_active, clip);
        if t.accent != t.seg_active {
            self.fill_rect(PixelRect::new(banner.x0, banner.y1 - 5, banner.x1, banner.y1), t.accent, clip);
        }
        let heading = self.fit_text_width(
            FontFace::Bold,
            23.0,
            &raw_heading,
            (banner.width() - 16) as f32,
        );
        self.draw_text_centered(
            FontFace::Bold,
            23.0,
            &heading,
            (banner.x0 + banner.x1) as f32 * 0.5,
            (banner.y0 + banner.y1) as f32 * 0.5,
            INK_WHITE,
            banner.intersect(clip),
        );
        self.draw_text(
            FontFace::Bold,
            24.0,
            &format!("{}/{}", solved, total),
            (banner.x1 + 16) as f32,
            52.0,
            if solved > 0 { t.accent } else { t.ink },
            clip,
        );

        if landscape {
            let bar_x = self.draw_index_landscape_single_bar(
                15,
                54,
                3,
                filters_open,
                manage_mode,
                query.has_non_folder_filters(),
                hits,
                clip,
            );
            if let Some(bat) = battery {
                if bar_x - (banner.x1 + 96) >= 110 {
                    self.draw_battery_badge(bar_x - 20, 42.0, bat, clip);
                }
            }
            self.draw_hline(36, sw - 36, 82, 4, t.ink, clip);
            86
        } else {
            let util_x = self.draw_index_top_utility_buttons(16, 56, 3, hits, clip);
            if let Some(bat) = battery {
                self.draw_battery_badge(util_x - 20, 44.0, bat, clip);
            }
            self.draw_index_toolbar_strip(
                88,
                60,
                3,
                filters_open,
                manage_mode,
                query.has_non_folder_filters(),
                hits,
                clip,
            );
            self.draw_hline(36, sw - 36, 162, 4, t.ink, clip);
            166
        }
    }

    /// Landscape single-row toolbar (`Filters | Folders | Manage | Stats | Online | Light | Settings | Exit`).
    /// Returns the leftmost `x` coordinate of the bar so battery badge can sit cleanly to its left.
    #[allow(clippy::too_many_arguments)]
    fn draw_index_landscape_single_bar(
        &mut self,
        y: i32,
        h: i32,
        border_w: i32,
        filters_open: bool,
        manage_mode: bool,
        filters_active: bool,
        hits: &mut Vec<HitRegion<IndexClick>>,
        clip: PixelRect,
    ) -> i32 {
        let t = self.theme;
        let sw = self.width as i32;
        let buttons: [(&str, i32, Option<crate::prefs::Rgb>, IndexClick); 8] = [
            (
                if filters_active { "Filters *" } else { "Filters" },
                122,
                if filters_open || filters_active { Some(t.seg_active) } else { None },
                IndexClick::ToggleLocalFilters,
            ),
            ("Folders", 118, None, IndexClick::OpenFolders),
            (
                "Manage",
                118,
                if manage_mode { Some(t.accent) } else { None },
                IndexClick::ToggleManage,
            ),
            ("Stats", 102, None, IndexClick::OpenStats),
            ("Online", 114, None, IndexClick::OpenOnline),
            ("Light", 102, None, IndexClick::OpenFrontlight),
            ("Settings", 124, None, IndexClick::OpenSettings),
            ("Exit", 86, None, IndexClick::ExitToKobo),
        ];
        let gap = 8;
        let total_w: i32 = buttons.iter().map(|b| b.1).sum::<i32>() + gap * (buttons.len() as i32 - 1);
        let start_x = sw - 36 - total_w;
        let mut x = start_x;
        for (lbl, w, fill_col, id) in buttons {
            let r = PixelRect::from_xywh(x, y, w, h);
            if let Some(bg) = fill_col {
                self.fill_rect(r, bg, clip);
            } else {
                self.stroke_rect(r, border_w, t.ink, clip);
            }
            self.draw_text_centered(
                FontFace::SemiBold,
                21.0,
                lbl,
                (r.x0 + r.x1) as f32 * 0.5,
                (r.y0 + r.y1) as f32 * 0.5,
                if fill_col.is_some() { INK_WHITE } else { t.ink },
                clip,
            );
            hits.push(HitRegion { rect: r, id });
            x += w + gap;
        }
        start_x
    }

    /// Portrait top-right utility buttons (`Light`, `Settings`, `Exit`), sized generously for fingertips.
    /// Returns the leftmost `x` coordinate of the buttons.
    fn draw_index_top_utility_buttons(
        &mut self,
        y: i32,
        h: i32,
        border_w: i32,
        hits: &mut Vec<HitRegion<IndexClick>>,
        clip: PixelRect,
    ) -> i32 {
        let t = self.theme;
        let sw = self.width as i32;
        let buttons = [
            ("Light", 112, IndexClick::OpenFrontlight),
            ("Settings", 148, IndexClick::OpenSettings),
            ("Exit", 104, IndexClick::ExitToKobo),
        ];
        let gap = 10;
        let total_w: i32 = buttons.iter().map(|b| b.1).sum::<i32>() + gap * (buttons.len() as i32 - 1);
        let start_x = sw - 36 - total_w;
        let mut x = start_x;
        for (lbl, w, id) in buttons {
            let r = PixelRect::from_xywh(x, y, w, h);
            self.stroke_rect(r, border_w, t.ink, clip);
            self.draw_text_centered(
                FontFace::SemiBold,
                23.0,
                lbl,
                (r.x0 + r.x1) as f32 * 0.5,
                (r.y0 + r.y1) as f32 * 0.5,
                t.ink,
                clip,
            );
            hits.push(HitRegion { rect: r, id });
            x += w + gap;
        }
        start_x
    }

    /// Portrait full-width 5-button toolbar (`Filters | Folders | Manage | Stats | Browse Online`).
    #[allow(clippy::too_many_arguments)]
    fn draw_index_toolbar_strip(
        &mut self,
        y: i32,
        h: i32,
        border_w: i32,
        filters_open: bool,
        manage_mode: bool,
        filters_active: bool,
        hits: &mut Vec<HitRegion<IndexClick>>,
        clip: PixelRect,
    ) {
        let t = self.theme;
        let sw = self.width as i32;
        let buttons: [(&str, Option<crate::prefs::Rgb>, IndexClick); 5] = [
            (
                if filters_active { "Filters *" } else { "Filters" },
                if filters_open || filters_active { Some(t.seg_active) } else { None },
                IndexClick::ToggleLocalFilters,
            ),
            ("Folders", None, IndexClick::OpenFolders),
            (
                "Manage",
                if manage_mode { Some(t.accent) } else { None },
                IndexClick::ToggleManage,
            ),
            ("Stats", None, IndexClick::OpenStats),
            ("Browse Online", None, IndexClick::OpenOnline),
        ];
        let margin = 36;
        let gap = 12;
        let n = buttons.len() as i32;
        let total_w = sw - margin * 2;
        let btn_w = (total_w - gap * (n - 1)) / n;
        let btn_count = buttons.len();
        for (i, (lbl, fill_col, id)) in buttons.into_iter().enumerate() {
            let x = margin + i as i32 * (btn_w + gap);
            let w = if i + 1 == btn_count { (margin + total_w) - x } else { btn_w };
            let r = PixelRect::from_xywh(x, y, w, h);
            if let Some(bg) = fill_col {
                self.fill_rect(r, bg, clip);
            } else {
                self.stroke_rect(r, border_w, t.ink, clip);
            }
            self.draw_text_centered(
                FontFace::SemiBold,
                21.0,
                lbl,
                (r.x0 + r.x1) as f32 * 0.5,
                (r.y0 + r.y1) as f32 * 0.5,
                if fill_col.is_some() { INK_WHITE } else { t.ink },
                clip,
            );
            hits.push(HitRegion { rect: r, id });
        }
    }

    /// Renders a **Folder Card** with a top-left tab,
    /// 2×2 puzzle preview mosaic, solved/total counter, and full Manage Mode selection checkbox.
    #[allow(clippy::too_many_arguments)]
    fn draw_folder_card(
        &mut self,
        card: PixelRect,
        folder_name: &str,
        puzzles: &[Puzzle],
        docs: &[PuzzleDoc],
        meta: &LibraryMeta,
        manage_mode: bool,
        is_sel: bool,
        border_w: i32,
        hits: &mut Vec<HitRegion<IndexClick>>,
        clip: PixelRect,
    ) {
        let t = self.theme;
        let (total, solved, in_prog, previews) = folder_summary(folder_name, puzzles, docs, meta);
        let pinned = meta.is_folder_pinned(folder_name);

        let tab_h = 34;
        let tab_w = ((card.width() as f32 * 0.44) as i32).clamp(112, 184);
        let tab = PixelRect::from_xywh(card.x0, card.y0, tab_w, tab_h);
        let body = PixelRect::new(card.x0, card.y0 + tab_h - 2, card.x1 - 4, card.y1 - 4);

        // Second-sheet edge tucked behind the folder body
        self.draw_hline(body.x0 + 6, body.x1 + 4, body.y1 + 2, 2, t.light_rule, clip);
        self.draw_vline(body.x1 + 2, body.y0 + 8, body.y1 + 4, 2, t.light_rule, clip);

        // Raised folder tab (solid carbon black or accent when selected)
        let tab_bg = if is_sel || pinned {
            t.accent
        } else {
            t.seg_active
        };
        self.fill_rect(tab, tab_bg, clip);
        let tab_lbl = if pinned && !manage_mode {
            "FOLDER · PIN"
        } else {
            "FOLDER"
        };
        self.draw_text_centered(
            FontFace::Bold,
            15.0,
            tab_lbl,
            (tab.x0 + tab.x1) as f32 * 0.5,
            (tab.y0 + tab.y1) as f32 * 0.5,
            INK_WHITE,
            clip,
        );

        // Right shoulder next to folder tab: checkbox in Manage Mode, else solved/total fraction
        if manage_mode {
            let cb = PixelRect::from_xywh(body.x1 - 36, card.y0 + 1, 32, 32);
            if is_sel {
                self.fill_rect(cb, t.accent, clip);
                self.draw_checkmark(cb, INK_WHITE, clip);
            } else {
                self.stroke_rect(cb, 2, t.ink, clip);
            }
        } else if total > 0 {
            let frac = format!("{}/{} solved", solved, total);
            self.draw_text_right(
                FontFace::SemiBold,
                17.0,
                &frac,
                (body.x1 - 4) as f32,
                (card.y0 + 23) as f32,
                if solved == total {
                    t.accent
                } else if solved > 0 || in_prog > 0 {
                    t.ink
                } else {
                    t.muted
                },
                clip,
            );
        }

        // Main folder frame
        self.fill_rect(body, t.paper, clip);
        self.stroke_rect(
            body,
            if is_sel { 5 } else { border_w },
            if is_sel { t.accent } else { t.ink },
            clip,
        );

        // Upper 2×2 puzzle miniature mosaic inside the folder body
        let footer_h = 54;
        let mosaic_outer = PixelRect::new(
            body.x0 + 16,
            body.y0 + 14,
            body.x1 - 16,
            body.y1 - footer_h - 12,
        );
        if total == 0 {
            self.fill_rect(mosaic_outer, t.zebra, clip);
            self.stroke_rect(mosaic_outer, 1, t.light_rule, clip);
            self.draw_text_centered(
                FontFace::Medium,
                19.0,
                "Empty folder",
                (mosaic_outer.x0 + mosaic_outer.x1) as f32 * 0.5,
                (mosaic_outer.y0 + mosaic_outer.y1) as f32 * 0.5,
                t.muted,
                clip,
            );
        } else {
            let mgap = 10;
            let qw = ((mosaic_outer.width() - mgap) / 2).max(24);
            let qh = ((mosaic_outer.height() - mgap) / 2).max(24);
            for slot in 0..4 {
                let qc = (slot % 2) as i32;
                let qr = (slot / 2) as i32;
                let qx = mosaic_outer.x0 + qc * (qw + mgap);
                let qy = mosaic_outer.y0 + qr * (qh + mgap);
                let qrect = PixelRect::from_xywh(qx, qy, qw, qh);
                self.fill_rect(qrect, t.paper, clip);
                self.stroke_rect(qrect, 1, t.light_rule, clip);
                if let Some(&pidx) = previews.get(slot) {
                    let inset = PixelRect::new(qrect.x0 + 6, qrect.y0 + 6, qrect.x1 - 6, qrect.y1 - 6);
                    if docs[pidx].has_any_progress() {
                        self.render_mini_preview(&puzzles[pidx], &docs[pidx], inset, clip);
                    } else {
                        self.draw_empty_grid_motif(inset, clip);
                    }
                } else {
                    self.fill_rect(
                        PixelRect::new(qrect.x0 + 1, qrect.y0 + 1, qrect.x1 - 1, qrect.y1 - 1),
                        t.zebra,
                        clip,
                    );
                }
            }
        }

        // Bottom caption strip with folder name + total count
        let sep_y = body.y1 - footer_h;
        self.draw_hline(body.x0, body.x1, sep_y, 2, t.ink, clip);
        let cnt_lbl = if total == 1 {
            "1 puzzle".to_string()
        } else {
            format!("{} puzzles", total)
        };
        let cnt_w = self.measure_text(FontFace::Medium, 18.0, &cnt_lbl);
        let name_right = ((body.x1 - 14) as f32 - cnt_w - 12.0).floor() as i32;
        let name_max_w = (name_right - (body.x0 + 16)).max(40) as f32;
        let name_fit = self.fit_text_width(FontFace::Bold, 23.0, folder_name, name_max_w);
        let name_clip = PixelRect::new(body.x0 + 16, sep_y, name_right.max(body.x0 + 16), body.y1)
            .intersect(clip);
        self.draw_text(
            FontFace::Bold,
            23.0,
            &name_fit,
            (body.x0 + 16) as f32,
            (body.y1 - 18) as f32,
            t.ink,
            name_clip,
        );
        self.draw_text_right(
            FontFace::Medium,
            18.0,
            &cnt_lbl,
            (body.x1 - 14) as f32,
            (body.y1 - 19) as f32,
            t.muted,
            clip,
        );

        hits.push(HitRegion {
            rect: card.intersect(clip),
            id: IndexClick::OpenFolder(folder_name.to_string()),
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn render_cards_instrument(
        &mut self,
        puzzles: &[Puzzle],
        docs: &[PuzzleDoc],
        meta: &LibraryMeta,
        slice: &[LibraryItem],
        top_y: i32,
        bottom_limit: i32,
        manage_mode: bool,
        selected_ids: &HashSet<String>,
        selected_folders: &HashSet<String>,
        hits: &mut Vec<HitRegion<IndexClick>>,
        clip: PixelRect,
    ) {
        let t = self.theme;
        let sw = self.width as i32;
        let landscape = self.is_landscape();
        let margin = 36;
        let gap = 20;
        let (cols, rows) = if landscape { (4, 2) } else { (2, 4) };
        let card_w = (sw - margin * 2 - gap * (cols - 1)) / cols;
        let avail_h = (bottom_limit - top_y - gap * (rows - 1)).max(240);
        let card_h = (avail_h / rows).min(if landscape { 510 } else { 342 });

        for (slot, item) in slice.iter().enumerate() {
            let col = slot as i32 % cols;
            let row = slot as i32 / cols;
            let x0 = margin + col * (card_w + gap);
            let y0 = top_y + row * (card_h + gap);
            let card = PixelRect::from_xywh(x0, y0, card_w, card_h);
            if card.y0 >= bottom_limit {
                break;
            }

            let idx = match item {
                LibraryItem::Folder(fname) => {
                    let is_sel = manage_mode && selected_folders.contains(fname);
                    self.draw_folder_card(
                        card,
                        fname,
                        puzzles,
                        docs,
                        meta,
                        manage_mode,
                        is_sel,
                        2,
                        hits,
                        clip,
                    );
                    continue;
                }
                LibraryItem::Puzzle(idx) => *idx,
            };

            let puzzle = &puzzles[idx];
            let doc = &docs[idx];
            let is_sel = manage_mode && selected_ids.contains(&puzzle.id);
            self.stroke_rect(
                card,
                if is_sel { 5 } else { 2 },
                if is_sel { t.accent } else { t.ink },
                clip,
            );

            let badge = PixelRect::from_xywh(x0, y0, 68, 48);
            self.fill_rect(badge, if is_sel { t.accent } else { t.seg_active }, clip);
            self.draw_text_centered(
                FontFace::Bold,
                24.0,
                &format!("{:02}", puzzle.number),
                (badge.x0 + badge.x1) as f32 * 0.5,
                (badge.y0 + badge.y1) as f32 * 0.5,
                INK_WHITE,
                clip,
            );

            let dim = format!("{}×{}", puzzle.width, puzzle.height);
            self.draw_text(FontFace::Bold, 22.0, &dim, (x0 + 80) as f32, (y0 + 33) as f32, t.ink, clip);

            // Multi-select checkbox when in Manage Mode, else Pin + Status
            if manage_mode {
                let cb = PixelRect::from_xywh(x0 + card_w - 46, y0 + 7, 34, 34);
                if is_sel {
                    self.fill_rect(cb, t.accent, clip);
                    self.draw_checkmark(cb, INK_WHITE, clip);
                } else {
                    self.stroke_rect(cb, 2, t.ink, clip);
                }
            } else {
                let mut right_x = (x0 + card_w - 14) as f32;
                if meta.is_pinned(&puzzle.id) {
                    let pin_r = PixelRect::from_xywh(x0 + card_w - 60, y0 + 11, 48, 26);
                    self.fill_rect(pin_r, t.accent, clip);
                    self.draw_text_centered(
                        FontFace::Bold,
                        15.0,
                        "PIN",
                        (pin_r.x0 + pin_r.x1) as f32 * 0.5,
                        (pin_r.y0 + pin_r.y1) as f32 * 0.5,
                        INK_WHITE,
                        clip,
                    );
                    right_x -= 56.0;
                }
                let status = if doc.solved {
                    "Solved"
                } else if doc.has_any_progress() {
                    if landscape { "Started" } else { "In progress" }
                } else {
                    ""
                };
                if !status.is_empty() {
                    self.draw_text_right(
                        FontFace::SemiBold,
                        18.0,
                        status,
                        right_x,
                        (y0 + 32) as f32,
                        if doc.solved { t.accent } else { t.muted },
                        clip,
                    );
                }
            }

            self.draw_hline(x0, x0 + card_w, y0 + 48, 2, t.light_rule, clip);

            let thumb_h = (card_h - 110).max(40);
            let thumb = PixelRect::from_xywh(x0 + 22, y0 + 58, card_w - 44, thumb_h);
            if doc.has_any_progress() {
                self.render_mini_preview(puzzle, doc, thumb, clip);
            } else {
                self.draw_empty_grid_motif(thumb, clip);
            }

            self.draw_hline(x0, x0 + card_w, y0 + card_h - 46, 2, t.light_rule, clip);
            let bottom_raw = if doc.solved {
                puzzle.title.clone()
            } else if let Some(f) = meta.folder_of(puzzle) {
                format!("[{}]", f)
            } else {
                "Unsolved".into()
            };
            let bottom_face = if doc.solved {
                FontFace::SemiBold
            } else {
                FontFace::Regular
            };
            let bottom_right = x0 + card_w - 94;
            let bottom_fit = self.fit_text_width(
                bottom_face,
                20.0,
                &bottom_raw,
                (bottom_right - (x0 + 14)).max(40) as f32,
            );
            let bottom_clip =
                PixelRect::new(x0 + 14, y0 + card_h - 46, bottom_right, y0 + card_h).intersect(clip);
            self.draw_text(
                bottom_face,
                20.0,
                &bottom_fit,
                (x0 + 14) as f32,
                (y0 + card_h - 15) as f32,
                if doc.solved { t.ink } else { t.muted },
                bottom_clip,
            );
            self.draw_difficulty_bars(puzzle.difficulty, x0 + card_w - 82, y0 + card_h - 29, clip);

            hits.push(HitRegion {
                rect: card.intersect(clip),
                id: IndexClick::OpenPuzzle(idx),
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_cards_paperback(
        &mut self,
        puzzles: &[Puzzle],
        docs: &[PuzzleDoc],
        meta: &LibraryMeta,
        slice: &[LibraryItem],
        top_y: i32,
        bottom_limit: i32,
        manage_mode: bool,
        selected_ids: &HashSet<String>,
        selected_folders: &HashSet<String>,
        hits: &mut Vec<HitRegion<IndexClick>>,
        clip: PixelRect,
    ) {
        let t = self.theme;
        let sw = self.width as i32;
        let landscape = self.is_landscape();
        let margin = 36;
        let gap = 22;
        let (cols, rows) = if landscape { (4, 2) } else { (3, 3) };
        let cell_w = (sw - margin * 2 - gap * (cols - 1)) / cols;
        let avail_h = (bottom_limit - top_y - gap * (rows - 1)).max(240);
        let cell_h = (avail_h / rows).min(if landscape { 510 } else { 436 });

        for (slot, item) in slice.iter().enumerate() {
            let col = slot as i32 % cols;
            let row = slot as i32 / cols;
            let x0 = margin + col * (cell_w + gap);
            let y0 = top_y + row * (cell_h + gap);
            let card = PixelRect::from_xywh(x0, y0, cell_w, cell_h);
            if card.y0 >= bottom_limit {
                break;
            }
            let idx = match item {
                LibraryItem::Folder(fname) => {
                    let is_sel = manage_mode && selected_folders.contains(fname);
                    self.draw_folder_card(
                        card,
                        fname,
                        puzzles,
                        docs,
                        meta,
                        manage_mode,
                        is_sel,
                        2,
                        hits,
                        clip,
                    );
                    continue;
                }
                LibraryItem::Puzzle(idx) => *idx,
            };
            let puzzle = &puzzles[idx];
            let doc = &docs[idx];
            let is_sel = manage_mode && selected_ids.contains(&puzzle.id);

            let pic_h = (cell_h - 76).max(80);
            let pic_box = PixelRect::from_xywh(x0, y0, cell_w, pic_h);
            self.stroke_rect(
                pic_box,
                if is_sel { 5 } else { 2 },
                if is_sel { t.accent } else { t.ink },
                clip,
            );
            if doc.has_any_progress() {
                self.render_mini_preview(puzzle, doc, pic_box, clip);
            } else {
                self.draw_text_centered(
                    FontFace::Bold,
                    52.0,
                    &format!("#{}", puzzle.number),
                    (pic_box.x0 + pic_box.x1) as f32 * 0.5,
                    (pic_box.y0 + pic_box.y1) as f32 * 0.5,
                    t.light_rule,
                    clip,
                );
            }

            if manage_mode {
                let cb = PixelRect::from_xywh(pic_box.x1 - 44, pic_box.y0 + 10, 34, 34);
                self.fill_rect(cb, if is_sel { t.accent } else { t.paper }, clip);
                if is_sel {
                    self.draw_checkmark(cb, INK_WHITE, clip);
                } else {
                    self.stroke_rect(cb, 2, t.ink, clip);
                }
            } else if meta.is_pinned(&puzzle.id) {
                let pin_r = PixelRect::from_xywh(pic_box.x1 - 52, pic_box.y0 + 6, 46, 24);
                self.fill_rect(pin_r, t.accent, clip);
                self.draw_text_centered(
                    FontFace::Bold,
                    14.0,
                    "PIN",
                    (pin_r.x0 + pin_r.x1) as f32 * 0.5,
                    (pin_r.y0 + pin_r.y1) as f32 * 0.5,
                    INK_WHITE,
                    clip,
                );
            }

            let cap_y = pic_box.y1 + 28;
            let left_raw = if doc.solved {
                format!("#{}  {}", puzzle.number, puzzle.title)
            } else {
                format!("#{}   {}×{}", puzzle.number, puzzle.width, puzzle.height)
            };
            let left_fit = self.fit_text_width(FontFace::SemiBold, 21.0, &left_raw, cell_w as f32);
            let left_clip = PixelRect::new(x0, pic_box.y1, x0 + cell_w, y0 + cell_h).intersect(clip);
            self.draw_text(
                FontFace::SemiBold,
                21.0,
                &left_fit,
                x0 as f32,
                cap_y as f32,
                if doc.solved { t.accent } else { t.ink },
                left_clip,
            );
            self.draw_difficulty_bars(puzzle.difficulty, x0, cap_y + 12, clip);

            if let Some(f) = meta.folder_of(puzzle) {
                let f_fit = self.fit_text_width(
                    FontFace::Medium,
                    18.0,
                    f,
                    (cell_w - 86).max(40) as f32,
                );
                let f_clip = PixelRect::new(x0 + 82, cap_y, x0 + cell_w, y0 + cell_h).intersect(clip);
                self.draw_text_right(
                    FontFace::Medium,
                    18.0,
                    &f_fit,
                    (x0 + cell_w) as f32,
                    (cap_y + 22) as f32,
                    t.muted,
                    f_clip,
                );
            }

            hits.push(HitRegion {
                rect: card.intersect(clip),
                id: IndexClick::OpenPuzzle(idx),
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_cards_pocket(
        &mut self,
        puzzles: &[Puzzle],
        docs: &[PuzzleDoc],
        meta: &LibraryMeta,
        slice: &[LibraryItem],
        top_y: i32,
        bottom_limit: i32,
        manage_mode: bool,
        selected_ids: &HashSet<String>,
        selected_folders: &HashSet<String>,
        hits: &mut Vec<HitRegion<IndexClick>>,
        clip: PixelRect,
    ) {
        let t = self.theme;
        let sw = self.width as i32;
        let landscape = self.is_landscape();
        let margin = 36;
        let gap = 20;
        let (cols, rows) = if landscape { (4, 2) } else { (3, 3) };
        let card_w = (sw - margin * 2 - gap * (cols - 1)) / cols;
        let avail_h = (bottom_limit - top_y - gap * (rows - 1)).max(240);
        let card_h = (avail_h / rows).min(if landscape { 510 } else { 450 });

        for (slot, item) in slice.iter().enumerate() {
            let col = slot as i32 % cols;
            let row = slot as i32 / cols;
            let x0 = margin + col * (card_w + gap);
            let y0 = top_y + row * (card_h + gap);
            let card = PixelRect::from_xywh(x0, y0, card_w, card_h);
            if card.y0 >= bottom_limit {
                break;
            }
            let idx = match item {
                LibraryItem::Folder(fname) => {
                    let is_sel = manage_mode && selected_folders.contains(fname);
                    self.draw_folder_card(
                        card,
                        fname,
                        puzzles,
                        docs,
                        meta,
                        manage_mode,
                        is_sel,
                        3,
                        hits,
                        clip,
                    );
                    continue;
                }
                LibraryItem::Puzzle(idx) => *idx,
            };
            let puzzle = &puzzles[idx];
            let doc = &docs[idx];
            let is_sel = manage_mode && selected_ids.contains(&puzzle.id);
            self.stroke_rect(card, if is_sel { 5 } else { 3 }, if is_sel { t.accent } else { t.ink }, clip);

            let hdr = PixelRect::from_xywh(x0, y0, card_w, 48);
            self.fill_rect(
                hdr,
                if is_sel || meta.is_pinned(&puzzle.id) { t.accent } else { t.seg_active },
                clip,
            );
            if manage_mode {
                let cb = PixelRect::from_xywh(x0 + 12, y0 + 10, 28, 28);
                if is_sel {
                    self.fill_rect(cb, INK_WHITE, clip);
                    self.draw_checkmark(cb, t.accent, clip);
                } else {
                    self.stroke_rect(cb, 2, INK_WHITE, clip);
                }
                let num_txt = format!("{:02}", puzzle.number);
                self.draw_text(FontFace::Bold, 24.0, &num_txt, (x0 + 50) as f32, (y0 + 34) as f32, INK_WHITE, clip);
            } else {
                let num_txt = if meta.is_pinned(&puzzle.id) {
                    format!("{:02} PIN", puzzle.number)
                } else {
                    format!("{:02}", puzzle.number)
                };
                self.draw_text(FontFace::Bold, 24.0, &num_txt, (x0 + 16) as f32, (y0 + 34) as f32, INK_WHITE, clip);
            }
            self.draw_text_right(
                FontFace::Bold,
                20.0,
                &format!("{}×{}", puzzle.width, puzzle.height),
                (x0 + card_w - 14) as f32,
                (y0 + 33) as f32,
                INK_WHITE,
                clip,
            );

            let thumb = PixelRect::from_xywh(x0 + 16, y0 + 60, card_w - 32, (card_h - 122).max(40));
            if doc.has_any_progress() {
                self.render_mini_preview(puzzle, doc, thumb, clip);
            } else {
                self.draw_empty_grid_motif(thumb, clip);
            }

            self.draw_hline(x0, x0 + card_w, y0 + card_h - 50, 2, t.ink, clip);
            if doc.solved {
                let title_fit = self.fit_text_width(
                    FontFace::Bold,
                    20.0,
                    &puzzle.title,
                    (card_w - 28).max(40) as f32,
                );
                let title_clip =
                    PixelRect::new(x0 + 14, y0 + card_h - 50, x0 + card_w - 14, y0 + card_h)
                        .intersect(clip);
                self.draw_text(
                    FontFace::Bold,
                    20.0,
                    &title_fit,
                    (x0 + 14) as f32,
                    (y0 + card_h - 17) as f32,
                    t.accent,
                    title_clip,
                );
            } else {
                self.draw_difficulty_bars(puzzle.difficulty, x0 + 14, y0 + card_h - 31, clip);
                let tag_raw = if manage_mode {
                    "EDIT"
                } else if let Some(f) = meta.folder_of(puzzle) {
                    f
                } else if doc.has_any_progress() {
                    "STARTED"
                } else {
                    ""
                };
                if !tag_raw.is_empty() {
                    let tag_fit = self.fit_text_width(
                        FontFace::Bold,
                        17.0,
                        tag_raw,
                        (card_w - 104).max(40) as f32,
                    );
                    let tag_clip = PixelRect::new(
                        x0 + 88,
                        y0 + card_h - 50,
                        x0 + card_w - 14,
                        y0 + card_h,
                    )
                    .intersect(clip);
                    self.draw_text_right(
                        FontFace::Bold,
                        17.0,
                        &tag_fit,
                        (x0 + card_w - 14) as f32,
                        (y0 + card_h - 18) as f32,
                        if manage_mode { t.accent } else { t.ink },
                        tag_clip,
                    );
                }
            }

            hits.push(HitRegion {
                rect: card.intersect(clip),
                id: IndexClick::OpenPuzzle(idx),
            });
        }
    }

    fn render_index_pagination(
        &mut self,
        cur_page: usize,
        total_pages: usize,
        matched_count: usize,
        hits: &mut Vec<HitRegion<IndexClick>>,
        clip: PixelRect,
    ) {
        let t = self.theme;
        let sw = self.width as i32;
        let sh = self.height as i32;
        let bar_y = sh - 84;
        self.draw_hline(36, sw - 36, bar_y, 2, t.ink, clip);

        let prev_r = PixelRect::from_xywh(36, bar_y + 12, 214, 58);
        let can_prev = cur_page > 0;
        self.stroke_rect(
            prev_r,
            2,
            if can_prev { t.ink } else { t.light_rule },
            clip,
        );
        self.draw_text_centered(
            FontFace::SemiBold,
            23.0,
            "Prev Page",
            (prev_r.x0 + prev_r.x1) as f32 * 0.5,
            (prev_r.y0 + prev_r.y1) as f32 * 0.5,
            if can_prev { t.ink } else { t.light_rule },
            clip,
        );
        if can_prev {
            hits.push(HitRegion {
                rect: prev_r,
                id: IndexClick::PrevPage,
            });
        }

        let lbl = format!("Page {} / {}   ({} shown)", cur_page + 1, total_pages, matched_count);
        self.draw_text_centered(
            FontFace::Medium,
            22.0,
            &lbl,
            sw as f32 * 0.5,
            (bar_y + 41) as f32,
            t.ink,
            clip,
        );

        let next_r = PixelRect::from_xywh(sw - 250, bar_y + 12, 214, 58);
        let can_next = cur_page + 1 < total_pages;
        self.stroke_rect(
            next_r,
            2,
            if can_next { t.ink } else { t.light_rule },
            clip,
        );
        self.draw_text_centered(
            FontFace::SemiBold,
            23.0,
            "Next Page",
            (next_r.x0 + next_r.x1) as f32 * 0.5,
            (next_r.y0 + next_r.y1) as f32 * 0.5,
            if can_next { t.ink } else { t.light_rule },
            clip,
        );
        if can_next {
            hits.push(HitRegion {
                rect: next_r,
                id: IndexClick::NextPage,
            });
        }
    }

    // =========================================================================
    // FULL LOCAL WEBPBN-GRADE FILTER & SORT PANEL
    // =========================================================================

    fn render_local_filter_panel(
        &mut self,
        q: &LocalQuery,
        mut y: i32,
        keyboard_open: bool,
        hits: &mut Vec<HitRegion<IndexClick>>,
        clip: PixelRect,
    ) -> i32 {
        let t = self.theme;
        let sw = self.width as i32;
        let landscape = self.is_landscape();
        let top = y;
        y += 12;

        let sb_x = 52;
        let sb_h = if landscape { 44 } else { 48 };
        let clr_w = if q.search_text.is_empty() { 0 } else { 52 };
        let sb_w = sw - 104 - clr_w - if clr_w > 0 { 8 } else { 0 };
        let sb = PixelRect::from_xywh(sb_x, y, sb_w, sb_h);
        self.stroke_rect(
            sb,
            if keyboard_open { 3 } else { 2 },
            if keyboard_open { t.accent } else { t.ink },
            clip,
        );
        if q.search_text.is_empty() {
            self.draw_text(
                FontFace::Regular,
                20.0,
                if keyboard_open {
                    "Filter local library by title, author, or #ID |"
                } else {
                    "Search local library (title, author, #ID)..."
                },
                (sb_x + 14) as f32,
                (y + sb_h / 2 + 7) as f32,
                t.muted,
                sb,
            );
        } else {
            let shown = if keyboard_open {
                format!("{}|", q.search_text)
            } else {
                q.search_text.clone()
            };
            self.draw_text(
                FontFace::SemiBold,
                22.0,
                &truncate_tail(&shown, if landscape { 84 } else { 54 }),
                (sb_x + 14) as f32,
                (y + sb_h / 2 + 8) as f32,
                t.ink,
                sb,
            );
        }
        hits.push(HitRegion {
            rect: sb,
            id: IndexClick::FocusLocalSearch,
        });
        if clr_w > 0 {
            let clr = PixelRect::from_xywh(sb.x1 + 8, y, clr_w, sb_h);
            self.stroke_rect(clr, 2, t.ink, clip);
            self.draw_text_centered(
                FontFace::Bold,
                22.0,
                "×",
                (clr.x0 + clr.x1) as f32 * 0.5,
                (clr.y0 + clr.y1) as f32 * 0.5,
                t.ink,
                clip,
            );
            hits.push(HitRegion {
                rect: clr,
                id: IndexClick::ClearLocalSearch,
            });
        }
        y += sb_h + 12;

        y = self.draw_local_seg(
            y,
            "Status",
            &LocalStatusFilter::ALL
                .iter()
                .map(|&s| (s.label(), s == q.status, IndexClick::SetLocalStatus(s)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );
        y = self.draw_local_seg(
            y,
            "Size",
            &SizeFilter::ALL
                .iter()
                .map(|&s| (s.label(), s == q.size, IndexClick::SetLocalSize(s)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );
        y = self.draw_local_seg(
            y,
            "Min Quality",
            &QualityFilter::ALL
                .iter()
                .map(|&m| (m.label(), m == q.min_quality, IndexClick::SetLocalQuality(m)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );
        y = self.draw_local_seg(
            y,
            "Difficulty",
            &DifficultyFilter::ALL
                .iter()
                .map(|&d| (d.label(), d == q.difficulty, IndexClick::SetLocalDifficulty(d)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );
        if landscape {
            // Single sleek 8-button Sort row on wide 1680 px screen!
            y = self.draw_local_seg(
                y,
                "Sort By",
                &LocalSortOrder::ALL
                    .iter()
                    .map(|&s| (s.label(), s == q.sort, IndexClick::SetLocalSort(s)))
                    .collect::<Vec<_>>(),
                hits,
                clip,
            );
        } else {
            y = self.draw_local_seg(
                y,
                "Sort By",
                &LocalSortOrder::ALL[0..4]
                    .iter()
                    .map(|&s| (s.label(), s == q.sort, IndexClick::SetLocalSort(s)))
                    .collect::<Vec<_>>(),
                hits,
                clip,
            );
            y = self.draw_local_seg(
                y,
                "",
                &LocalSortOrder::ALL[4..8]
                    .iter()
                    .map(|&s| (s.label(), s == q.sort, IndexClick::SetLocalSort(s)))
                    .collect::<Vec<_>>(),
                hits,
                clip,
            );
        }

        let reset_r = PixelRect::from_xywh(sw - 394, y + 4, 136, 46);
        self.stroke_rect(reset_r, 2, t.ink, clip);
        self.draw_text_centered(
            FontFace::SemiBold,
            19.0,
            "Reset",
            (reset_r.x0 + reset_r.x1) as f32 * 0.5,
            (reset_r.y0 + reset_r.y1) as f32 * 0.5,
            t.ink,
            clip,
        );
        hits.push(HitRegion {
            rect: reset_r,
            id: IndexClick::ResetLocalFilters,
        });

        let done_r = PixelRect::from_xywh(sw - 246, y + 4, 194, 46);
        self.fill_rect(done_r, t.accent, clip);
        self.draw_text_centered(
            FontFace::Bold,
            20.0,
            "Done",
            (done_r.x0 + done_r.x1) as f32 * 0.5,
            (done_r.y0 + done_r.y1) as f32 * 0.5,
            INK_WHITE,
            clip,
        );
        hits.push(HitRegion {
            rect: done_r,
            id: IndexClick::ApplyLocalFilters,
        });

        let bottom = y + 60;
        self.stroke_rect(PixelRect::new(36, top, sw - 36, bottom), 2, t.ink, clip);
        bottom + 12
    }

    fn draw_local_seg(
        &mut self,
        y: i32,
        label: &str,
        options: &[(&str, bool, IndexClick)],
        hits: &mut Vec<HitRegion<IndexClick>>,
        clip: PixelRect,
    ) -> i32 {
        let t = self.theme;
        let sw = self.width as i32;
        let lbl_w = 152;
        let x0 = 52 + lbl_w;
        let total_w = sw - x0 - 52;
        let row_h = if self.is_landscape() { 38 } else { 44 };
        let gap = if self.is_landscape() { 8 } else { 10 };
        let n = options.len().max(1) as i32;
        let seg_w = total_w / n;
        let font_sz = if options.len() >= 8 { 17.5 } else { 19.0 };

        if !label.is_empty() {
            self.draw_text(
                FontFace::SemiBold,
                21.0,
                label,
                54.0,
                (y + row_h / 2 + 7) as f32,
                t.ink,
                clip,
            );
        }
        for (i, (txt, sel, click)) in options.iter().enumerate() {
            let sx = x0 + i as i32 * seg_w;
            let sw_btn = if i + 1 == options.len() {
                (x0 + total_w) - sx
            } else {
                seg_w + 1
            };
            let r = PixelRect::from_xywh(sx, y, sw_btn, row_h);
            if *sel {
                self.fill_rect(r, t.seg_active, clip);
            } else {
                self.stroke_rect(r, 2, t.ink, clip);
            }
            self.draw_text_centered(
                FontFace::SemiBold,
                font_sz,
                txt,
                (r.x0 + r.x1) as f32 * 0.5,
                (r.y0 + r.y1) as f32 * 0.5,
                if *sel { INK_WHITE } else { t.ink },
                clip,
            );
            hits.push(HitRegion {
                rect: r,
                id: click.clone(),
            });
        }
        y + row_h + gap
    }

    // =========================================================================
    // MANAGE PUZZLE & MOVE-TO-FOLDER MODAL
    // =========================================================================

    pub fn render_manage_modal(
        &mut self,
        puzzles: &[Puzzle],
        docs: &[PuzzleDoc],
        meta: &LibraryMeta,
        modal: &ManageModal,
        hits: &mut Vec<HitRegion<IndexClick>>,
        clip: PixelRect,
    ) {
        let t = self.theme;
        let sw = self.width as i32;
        let sh = self.height as i32;
        let landscape = self.is_landscape();
        let box_w = 720;
        let x0 = (sw - box_w) / 2;

        // Handle Folder & multi-select Bulk modals first (no single puzzle idx needed)
        match modal {
            ManageModal::FolderActions {
                name,
                count,
                confirm_delete_all,
            } => {
                let count = *count;
                let confirm_delete_all = *confirm_delete_all;
                let pinned = meta.is_folder_pinned(name);
                let box_h = 626;
                let y0 = (sh - box_h) / 2;
                let rect = PixelRect::from_xywh(x0, y0, box_w, box_h);
                self.fill_rect(rect, t.paper, clip);
                self.stroke_rect(rect, 4, t.ink, clip);

                self.draw_text(
                    FontFace::Bold,
                    30.0,
                    &truncate_label(name, 26),
                    (x0 + 32) as f32,
                    (y0 + 48) as f32,
                    t.ink,
                    clip,
                );
                self.draw_text(
                    FontFace::Medium,
                    19.0,
                    &format!("Folder  ·  {} puzzle{}", count, if count == 1 { "" } else { "s" }),
                    (x0 + 32) as f32,
                    (y0 + 76) as f32,
                    t.muted,
                    clip,
                );
                let close_r = PixelRect::from_xywh(rect.x1 - 78, y0 + 16, 56, 54);
                self.stroke_rect(close_r, 2, t.ink, clip);
                self.draw_text_centered(
                    FontFace::Bold,
                    28.0,
                    "×",
                    (close_r.x0 + close_r.x1) as f32 * 0.5,
                    (close_r.y0 + close_r.y1) as f32 * 0.5,
                    t.ink,
                    clip,
                );
                hits.push(HitRegion {
                    rect: close_r,
                    id: IndexClick::CloseModal,
                });
                self.draw_hline(x0, rect.x1, y0 + 92, 2, t.ink, clip);

                let actions: [(String, &str, Option<crate::prefs::Rgb>, IndexClick); 5] = [
                    (
                        "Open Folder".into(),
                        "View and solve puzzles inside this folder",
                        Some(t.seg_active),
                        IndexClick::ModalOpenFolder(name.clone()),
                    ),
                    (
                        "Rename Folder...".into(),
                        "Edit the folder name on screen",
                        None,
                        IndexClick::ModalRenameFolder(name.clone()),
                    ),
                    (
                        if pinned { "Unpin Folder".into() } else { "Pin Folder to Top".into() },
                        if pinned {
                            "Remove pin so this folder sorts normally"
                        } else {
                            "Keep this folder pinned first in the library"
                        },
                        None,
                        IndexClick::ModalTogglePinFolder(name.clone()),
                    ),
                    (
                        "Delete Folder (Keep Puzzles)".into(),
                        "Removes the folder and moves its puzzles to Unsorted",
                        None,
                        IndexClick::ModalDeleteFolderKeep(name.clone()),
                    ),
                    (
                        if confirm_delete_all {
                            format!(
                                "Tap Again to Delete Folder & {} Puzzle{}",
                                count,
                                if count == 1 { "" } else { "s" }
                            )
                        } else {
                            "Delete Folder & Puzzles Inside".into()
                        },
                        "Removes folder and its puzzles from library (solved status and stats kept)",
                        if confirm_delete_all { Some(t.alert) } else { None },
                        IndexClick::ModalDeleteFolderAll(name.clone()),
                    ),
                ];

                let mut ay = y0 + 110;
                for (title, desc, fill_col, click) in actions {
                    let r = PixelRect::from_xywh(x0 + 28, ay, box_w - 56, 84);
                    if let Some(bg) = fill_col {
                        self.fill_rect(r, bg, clip);
                    } else {
                        self.stroke_rect(r, 2, t.ink, clip);
                    }
                    let inv = fill_col.is_some();
                    self.draw_text(
                        FontFace::Bold,
                        23.0,
                        &title,
                        (r.x0 + 22) as f32,
                        (r.y0 + 36) as f32,
                        if inv { INK_WHITE } else { t.ink },
                        clip,
                    );
                    self.draw_text(
                        FontFace::Regular,
                        18.0,
                        desc,
                        (r.x0 + 22) as f32,
                        (r.y0 + 64) as f32,
                        if inv { t.on_dark_muted } else { t.muted },
                        clip,
                    );
                    hits.push(HitRegion { rect: r, id: click });
                    ay += 98;
                }
                return;
            }
            ManageModal::BulkActions {
                puzzle_count,
                folder_count,
                confirm_reset,
                confirm_remove,
            } => {
                let puzzle_count = *puzzle_count;
                let folder_count = *folder_count;
                let confirm_reset = *confirm_reset;
                let confirm_remove = *confirm_remove;
                let total_count = puzzle_count + folder_count;
                let header_title = match (folder_count, puzzle_count) {
                    (f, 0) => format!("Manage {} Selected Folder{}", f, if f == 1 { "" } else { "s" }),
                    (0, p) => format!("Manage {} Selected Puzzle{}", p, if p == 1 { "" } else { "s" }),
                    (f, p) => format!(
                        "Manage {} Folder{} & {} Puzzle{}",
                        f,
                        if f == 1 { "" } else { "s" },
                        p,
                        if p == 1 { "" } else { "s" }
                    ),
                };

                let mut actions: Vec<(String, String, Option<crate::prefs::Rgb>, IndexClick)> =
                    Vec::new();
                actions.push((
                    format!("Pin All ({})", total_count),
                    "Pin all selected folders and puzzles to the top".into(),
                    None,
                    IndexClick::BulkPin(true),
                ));
                actions.push((
                    format!("Unpin All ({})", total_count),
                    "Remove favorite pin from all selected items".into(),
                    None,
                    IndexClick::BulkPin(false),
                ));
                if puzzle_count > 0 {
                    actions.push((
                        format!("Move {} Puzzle{} to Folder...", puzzle_count, if puzzle_count == 1 { "" } else { "s" }),
                        "Move selected puzzles into a folder or Unsorted".into(),
                        Some(t.seg_active),
                        IndexClick::BulkOpenFolderPicker,
                    ));
                    actions.push((
                        if confirm_reset {
                            format!(
                                "Tap Again to Reset {} Puzzle{}",
                                puzzle_count,
                                if puzzle_count == 1 { "" } else { "s" }
                            )
                        } else {
                            format!(
                                "Reset Progress for {} Puzzle{}",
                                puzzle_count,
                                if puzzle_count == 1 { "" } else { "s" }
                            )
                        },
                        "Clear squares and pencil notes on selected sheets".into(),
                        if confirm_reset { Some(t.alert) } else { None },
                        IndexClick::BulkResetSheets,
                    ));
                }
                actions.push((
                    if confirm_remove {
                        format!("Tap Again to Remove {} Selected", total_count)
                    } else if folder_count > 0 && puzzle_count == 0 {
                        format!(
                            "Delete {} Folder{} (Keep Puzzles)",
                            folder_count,
                            if folder_count == 1 { "" } else { "s" }
                        )
                    } else {
                        format!("Remove Selected ({}) from Library", total_count)
                    },
                    if folder_count > 0 && puzzle_count > 0 {
                        "Deletes selected folders (moving puzzles to Unsorted) & removes selected puzzles".into()
                    } else if folder_count > 0 {
                        "Deletes selected folders and moves their puzzles to Unsorted".into()
                    } else {
                        "Removes from library (solved status and stats are kept)".into()
                    },
                    if confirm_remove { Some(t.alert) } else { None },
                    IndexClick::BulkRemovePuzzles,
                ));

                let box_h = 128 + actions.len() as i32 * 98;
                let y0 = (sh - box_h) / 2;
                let rect = PixelRect::from_xywh(x0, y0, box_w, box_h);
                self.fill_rect(rect, t.paper, clip);
                self.stroke_rect(rect, 4, t.ink, clip);

                self.draw_text(
                    FontFace::Bold,
                    29.0,
                    &header_title,
                    (x0 + 32) as f32,
                    (y0 + 54) as f32,
                    t.ink,
                    clip,
                );
                let close_r = PixelRect::from_xywh(rect.x1 - 78, y0 + 16, 56, 54);
                self.stroke_rect(close_r, 2, t.ink, clip);
                self.draw_text_centered(
                    FontFace::Bold,
                    28.0,
                    "×",
                    (close_r.x0 + close_r.x1) as f32 * 0.5,
                    (close_r.y0 + close_r.y1) as f32 * 0.5,
                    t.ink,
                    clip,
                );
                hits.push(HitRegion {
                    rect: close_r,
                    id: IndexClick::CloseModal,
                });
                self.draw_hline(x0, rect.x1, y0 + 88, 2, t.ink, clip);

                let mut ay = y0 + 108;
                for (title, desc, fill_col, click) in actions {
                    let r = PixelRect::from_xywh(x0 + 28, ay, box_w - 56, 84);
                    if let Some(bg) = fill_col {
                        self.fill_rect(r, bg, clip);
                    } else {
                        self.stroke_rect(r, 2, t.ink, clip);
                    }
                    let inv = fill_col.is_some();
                    self.draw_text(
                        FontFace::Bold,
                        23.0,
                        &title,
                        (r.x0 + 22) as f32,
                        (r.y0 + 36) as f32,
                        if inv { INK_WHITE } else { t.ink },
                        clip,
                    );
                    self.draw_text(
                        FontFace::Regular,
                        18.0,
                        &desc,
                        (r.x0 + 22) as f32,
                        (r.y0 + 64) as f32,
                        if inv { t.on_dark_muted } else { t.muted },
                        clip,
                    );
                    hits.push(HitRegion { rect: r, id: click });
                    ay += 98;
                }
                return;
            }
            ManageModal::BulkFolderPicker { count, page } => {
                let count = *count;
                let per_page = 7usize;
                let total_pages = meta.folders.len().max(1).div_ceil(per_page);
                let cur_page = (*page).min(total_pages - 1);
                let paged = total_pages > 1;
                let start = cur_page * per_page;
                let slice = &meta.folders[start..(start + per_page).min(meta.folders.len())];
                let total_rows = 1 + slice.len();
                let pager_h = if paged { 66 } else { 0 };
                let box_h = (132 + total_rows as i32 * 68 + pager_h).min(sh - 64);
                let y0 = (sh - box_h) / 2;
                let rect = PixelRect::from_xywh(x0, y0, box_w, box_h);
                self.fill_rect(rect, t.paper, clip);
                self.stroke_rect(rect, 4, t.ink, clip);

                self.draw_text(
                    FontFace::Bold,
                    28.0,
                    &format!("Move {} Puzzle{} to Folder", count, if count == 1 { "" } else { "s" }),
                    (x0 + 32) as f32,
                    (y0 + 52) as f32,
                    t.ink,
                    clip,
                );
                let close_r = PixelRect::from_xywh(rect.x1 - 78, y0 + 16, 56, 50);
                self.stroke_rect(close_r, 2, t.ink, clip);
                self.draw_text_centered(
                    FontFace::Bold,
                    26.0,
                    "×",
                    (close_r.x0 + close_r.x1) as f32 * 0.5,
                    (close_r.y0 + close_r.y1) as f32 * 0.5,
                    t.ink,
                    clip,
                );
                hits.push(HitRegion {
                    rect: close_r,
                    id: IndexClick::CloseModal,
                });
                self.draw_hline(x0, rect.x1, y0 + 78, 2, t.ink, clip);

                let mut fy = y0 + 94;
                let ur = PixelRect::from_xywh(x0 + 28, fy, box_w - 56, 56);
                self.stroke_rect(ur, 2, t.ink, clip);
                self.draw_text(
                    FontFace::SemiBold,
                    23.0,
                    "Unsorted (No Folder)",
                    (ur.x0 + 22) as f32,
                    (ur.y0 + 36) as f32,
                    t.ink,
                    clip,
                );
                hits.push(HitRegion {
                    rect: ur,
                    id: IndexClick::BulkAssignFolder(None),
                });
                fy += 68;

                let list_lim = rect.y1 - pager_h - 8;
                for fname in slice {
                    if fy + 56 > list_lim {
                        break;
                    }
                    let r = PixelRect::from_xywh(x0 + 28, fy, box_w - 56, 56);
                    self.stroke_rect(r, 2, t.ink, clip);
                    let f_fit = self.fit_text_width(
                        FontFace::SemiBold,
                        23.0,
                        fname,
                        (r.width() - 44).max(40) as f32,
                    );
                    self.draw_text(
                        FontFace::SemiBold,
                        23.0,
                        &f_fit,
                        (r.x0 + 22) as f32,
                        (r.y0 + 36) as f32,
                        t.ink,
                        r.intersect(clip),
                    );
                    hits.push(HitRegion {
                        rect: r,
                        id: IndexClick::BulkAssignFolder(Some(fname.clone())),
                    });
                    fy += 68;
                }
                if paged {
                    self.draw_modal_folder_pager(rect, cur_page, total_pages, hits, clip);
                }
                return;
            }
            _ => {}
        }

        let idx = match modal {
            ManageModal::PuzzleActions { idx, .. }
            | ManageModal::FolderPicker { idx, .. }
            | ManageModal::PuzzleInfo { idx }
            | ManageModal::PuzzleSolved { idx, .. } => *idx,
            _ => return,
        };
        let Some(puzzle) = puzzles.get(idx) else {
            return;
        };
        let doc = &docs[idx];

        match modal {
            ManageModal::PuzzleSolved { idx: _, new_best } => {
                let new_best = *new_best;
                let is_pure = doc.checks_used == 0;
                if landscape {
                    // 2-Pane Horizontal Gallery Postcard (`1080 × 580`)
                    let card_w = 1080;
                    let card_h = 580;
                    let lx0 = (sw - card_w) / 2;
                    let ly0 = (sh - card_h) / 2;
                    let rect = PixelRect::from_xywh(lx0, ly0, card_w, card_h);
                    self.fill_rect(
                        PixelRect::from_xywh(lx0 + 10, ly0 + 10, card_w, card_h),
                        t.ink,
                        clip,
                    );
                    self.fill_rect(rect, t.paper, clip);
                    self.stroke_rect(rect, 4, t.ink, clip);
                    if t.accent != t.ink {
                        self.fill_rect(
                            PixelRect::new(rect.x0 + 4, rect.y0 + 4, rect.x1 - 4, rect.y0 + 14),
                            t.accent,
                            clip,
                        );
                    }

                    // Left pane: framed pixel artwork
                    let art_box = PixelRect::from_xywh(lx0 + 44, ly0 + 70, 440, 440);
                    self.stroke_rect(art_box, 3, t.ink, clip);
                    self.render_mini_preview(puzzle, doc, art_box.expand(-16), clip);

                    // Right pane: metadata, solve time, PURE / NEW BEST badges, actions
                    let rx0 = art_box.x1 + 48;
                    let rw = (rect.x1 - 44) - rx0;
                    let rcx = rx0 + rw / 2;

                    self.draw_text(
                        FontFace::Bold,
                        21.0,
                        &format!("PUZZLE SOLVED   ·   #{:02}   ·   {} × {}", puzzle.number, puzzle.width, puzzle.height),
                        rx0 as f32,
                        (ly0 + 104) as f32,
                        t.accent,
                        clip,
                    );
                    let text_clip = PixelRect::new(rx0, ly0, rect.x1 - 44, rect.y1).intersect(clip);
                    let title_fit =
                        self.fit_text_width(FontFace::Bold, 40.0, &puzzle.title, rw as f32);
                    self.draw_text(
                        FontFace::Bold,
                        40.0,
                        &title_fit,
                        rx0 as f32,
                        (ly0 + 166) as f32,
                        t.ink,
                        text_clip,
                    );
                    if !puzzle.author.trim().is_empty() {
                        let author_raw = format!("by {}", puzzle.author);
                        let author_fit = self.fit_text_width(
                            FontFace::Medium,
                            22.0,
                            &author_raw,
                            rw as f32,
                        );
                        self.draw_text(
                            FontFace::Medium,
                            22.0,
                            &author_fit,
                            rx0 as f32,
                            (ly0 + 206) as f32,
                            t.muted,
                            text_clip,
                        );
                    }
                    self.draw_difficulty_bars(puzzle.difficulty, rx0, ly0 + 230, clip);
                    self.draw_hline(rx0, rect.x1 - 44, ly0 + 270, 2, t.light_rule, clip);

                    // Solve Time & Badges strip
                    let time_lbl = if doc.elapsed_secs > 0 {
                        format!("Solved in {}", format_duration_exact(doc.elapsed_secs))
                    } else {
                        "Completed".to_string()
                    };
                    self.draw_text(
                        FontFace::Bold,
                        28.0,
                        &time_lbl,
                        rx0 as f32,
                        (ly0 + 322) as f32,
                        t.ink,
                        clip,
                    );
                    let mut bx = rx0;
                    if is_pure {
                        let pure_r = PixelRect::from_xywh(bx, ly0 + 344, 88, 32);
                        self.fill_rect(pure_r, t.seg_active, clip);
                        self.draw_text_centered(
                            FontFace::Bold,
                            16.0,
                            "PURE",
                            (pure_r.x0 + pure_r.x1) as f32 * 0.5,
                            (pure_r.y0 + pure_r.y1) as f32 * 0.5,
                            INK_WHITE,
                            clip,
                        );
                        bx += 100;
                    }
                    if new_best {
                        let best_r = PixelRect::from_xywh(bx, ly0 + 344, 128, 32);
                        self.fill_rect(best_r, t.accent, clip);
                        self.draw_text_centered(
                            FontFace::Bold,
                            16.0,
                            "NEW BEST",
                            (best_r.x0 + best_r.x1) as f32 * 0.5,
                            (best_r.y0 + best_r.y1) as f32 * 0.5,
                            INK_WHITE,
                            clip,
                        );
                    }

                    let btn_y = rect.y1 - 92;
                    let btn_w = (rw - 18) / 2;
                    let admire_r = PixelRect::from_xywh(rx0, btn_y, btn_w, 62);
                    self.stroke_rect(admire_r, 2, t.ink, clip);
                    self.draw_text_centered(
                        FontFace::SemiBold,
                        22.0,
                        "View Sheet",
                        (admire_r.x0 + admire_r.x1) as f32 * 0.5,
                        (admire_r.y0 + admire_r.y1) as f32 * 0.5,
                        t.ink,
                        clip,
                    );
                    hits.push(HitRegion {
                        rect: admire_r,
                        id: IndexClick::CloseModal,
                    });

                    let back_r = PixelRect::from_xywh(admire_r.x1 + 18, btn_y, btn_w, 62);
                    self.fill_rect(back_r, t.accent, clip);
                    self.draw_text_centered(
                        FontFace::Bold,
                        22.0,
                        "Back to Library",
                        (back_r.x0 + back_r.x1) as f32 * 0.5,
                        (back_r.y0 + back_r.y1) as f32 * 0.5,
                        INK_WHITE,
                        clip,
                    );
                    hits.push(HitRegion {
                        rect: back_r,
                        id: IndexClick::SolvedBackToIndex,
                    });
                    let _ = rcx;
                    return;
                }

                // PORTRAIT completion card with solve time + PURE / NEW BEST tags
                let box_h = 824;
                let y0 = (sh - box_h) / 2;
                let rect = PixelRect::from_xywh(x0, y0, box_w, box_h);
                let cx = (rect.x0 + rect.x1) / 2;
                self.fill_rect(rect, t.paper, clip);
                self.stroke_rect(rect, 4, t.ink, clip);
                if t.accent != t.ink {
                    self.fill_rect(
                        PixelRect::new(rect.x0 + 4, rect.y0 + 4, rect.x1 - 4, rect.y0 + 14),
                        t.accent,
                        clip,
                    );
                }

                self.draw_text_centered(
                    FontFace::Bold,
                    22.0,
                    &format!("PUZZLE SOLVED   ·   #{:02}   ·   {} × {}", puzzle.number, puzzle.width, puzzle.height),
                    cx as f32,
                    (y0 + 56) as f32,
                    t.accent,
                    clip,
                );

                let art_box = PixelRect::from_xywh(cx - 184, y0 + 88, 368, 368);
                self.stroke_rect(art_box, 3, t.ink, clip);
                self.render_mini_preview(puzzle, doc, art_box.expand(-16), clip);

                let p_max_w = (box_w - 64).max(120) as f32;
                let p_clip = PixelRect::new(x0 + 32, y0, rect.x1 - 32, rect.y1).intersect(clip);
                let title_fit =
                    self.fit_text_width(FontFace::Bold, 40.0, &puzzle.title, p_max_w);
                self.draw_text_centered(
                    FontFace::Bold,
                    40.0,
                    &title_fit,
                    cx as f32,
                    (art_box.y1 + 52) as f32,
                    t.ink,
                    p_clip,
                );
                if !puzzle.author.trim().is_empty() {
                    let author_raw = format!("by {}", puzzle.author);
                    let author_fit =
                        self.fit_text_width(FontFace::Medium, 23.0, &author_raw, p_max_w);
                    self.draw_text_centered(
                        FontFace::Medium,
                        23.0,
                        &author_fit,
                        cx as f32,
                        (art_box.y1 + 96) as f32,
                        t.muted,
                        p_clip,
                    );
                }
                self.draw_difficulty_bars(puzzle.difficulty, cx - 34, art_box.y1 + 122, clip);

                // Chronometer completion strip: Solved in MM:SS   [PURE]  [NEW BEST]
                let stat_y = art_box.y1 + 162;
                let time_lbl = if doc.elapsed_secs > 0 {
                    format!("Solved in {}", format_duration_exact(doc.elapsed_secs))
                } else {
                    "Completed".to_string()
                };
                let tw = self.measure_text(FontFace::Bold, 25.0, &time_lbl).ceil() as i32;
                let mut total_strip = tw;
                if is_pure {
                    total_strip += 14 + 84;
                }
                if new_best {
                    total_strip += 12 + 122;
                }
                let mut sx = cx - total_strip / 2;
                self.draw_text(
                    FontFace::Bold,
                    25.0,
                    &time_lbl,
                    sx as f32,
                    (stat_y + 24) as f32,
                    t.ink,
                    clip,
                );
                sx += tw;
                if is_pure {
                    sx += 14;
                    let pure_r = PixelRect::from_xywh(sx, stat_y, 84, 30);
                    self.fill_rect(pure_r, t.seg_active, clip);
                    self.draw_text_centered(
                        FontFace::Bold,
                        15.0,
                        "PURE",
                        (pure_r.x0 + pure_r.x1) as f32 * 0.5,
                        (pure_r.y0 + pure_r.y1) as f32 * 0.5,
                        INK_WHITE,
                        clip,
                    );
                    sx += 84;
                }
                if new_best {
                    sx += 12;
                    let best_r = PixelRect::from_xywh(sx, stat_y, 122, 30);
                    self.fill_rect(best_r, t.accent, clip);
                    self.draw_text_centered(
                        FontFace::Bold,
                        15.0,
                        "NEW BEST",
                        (best_r.x0 + best_r.x1) as f32 * 0.5,
                        (best_r.y0 + best_r.y1) as f32 * 0.5,
                        INK_WHITE,
                        clip,
                    );
                }

                let btn_y = rect.y1 - 92;
                let btn_w = (box_w - 84) / 2;
                let admire_r = PixelRect::from_xywh(x0 + 32, btn_y, btn_w, 64);
                self.stroke_rect(admire_r, 2, t.ink, clip);
                self.draw_text_centered(
                    FontFace::SemiBold,
                    23.0,
                    "View Sheet",
                    (admire_r.x0 + admire_r.x1) as f32 * 0.5,
                    (admire_r.y0 + admire_r.y1) as f32 * 0.5,
                    t.ink,
                    clip,
                );
                hits.push(HitRegion {
                    rect: admire_r,
                    id: IndexClick::CloseModal,
                });

                let back_r = PixelRect::from_xywh(admire_r.x1 + 20, btn_y, btn_w, 64);
                self.fill_rect(back_r, t.accent, clip);
                self.draw_text_centered(
                    FontFace::Bold,
                    23.0,
                    "Back to Library",
                    (back_r.x0 + back_r.x1) as f32 * 0.5,
                    (back_r.y0 + back_r.y1) as f32 * 0.5,
                    INK_WHITE,
                    clip,
                );
                hits.push(HitRegion {
                    rect: back_r,
                    id: IndexClick::SolvedBackToIndex,
                });
            }
            ManageModal::PuzzleActions {
                idx,
                confirm_reset,
                confirm_remove,
            } => {
                let idx = *idx;
                let confirm_reset = *confirm_reset;
                let confirm_remove = *confirm_remove;
                let box_h = 724;
                let y0 = (sh - box_h) / 2;
                let rect = PixelRect::from_xywh(x0, y0, box_w, box_h);
                self.fill_rect(rect, t.paper, clip);
                self.stroke_rect(rect, 4, t.ink, clip);

                let close_r = PixelRect::from_xywh(rect.x1 - 78, y0 + 16, 56, 54);
                let heading_raw = if doc.solved {
                    format!("#{:02}  {}", puzzle.number, puzzle.title)
                } else {
                    format!("#{:02}  ({}×{})", puzzle.number, puzzle.width, puzzle.height)
                };
                let heading_right = (close_r.x0 - 14).max(x0 + 92);
                let heading_fit = self.fit_text_width(
                    FontFace::Bold,
                    30.0,
                    &heading_raw,
                    (heading_right - (x0 + 32)).max(60) as f32,
                );
                let heading_clip =
                    PixelRect::new(x0 + 32, y0, heading_right, y0 + 70).intersect(clip);
                self.draw_text(
                    FontFace::Bold,
                    30.0,
                    &heading_fit,
                    (x0 + 32) as f32,
                    (y0 + 54) as f32,
                    t.ink,
                    heading_clip,
                );
                self.stroke_rect(close_r, 2, t.ink, clip);
                self.draw_text_centered(
                    FontFace::Bold,
                    28.0,
                    "×",
                    (close_r.x0 + close_r.x1) as f32 * 0.5,
                    (close_r.y0 + close_r.y1) as f32 * 0.5,
                    t.ink,
                    clip,
                );
                hits.push(HitRegion {
                    rect: close_r,
                    id: IndexClick::CloseModal,
                });

                let cur_folder = meta.folder_of(puzzle).unwrap_or("Unsorted");
                let sub = format!(
                    "{}×{}   |   Folder: {}   |   {}",
                    puzzle.width,
                    puzzle.height,
                    cur_folder,
                    if doc.solved { "Solved" } else if doc.has_any_progress() { "In progress" } else { "Unsolved" }
                );
                let sub_fit = self.fit_text_width(
                    FontFace::Regular,
                    20.0,
                    &sub,
                    (box_w - 64).max(60) as f32,
                );
                let sub_clip =
                    PixelRect::new(x0 + 32, y0 + 66, rect.x1 - 32, y0 + 106).intersect(clip);
                self.draw_text(
                    FontFace::Regular,
                    20.0,
                    &sub_fit,
                    (x0 + 32) as f32,
                    (y0 + 88) as f32,
                    t.muted,
                    sub_clip,
                );
                self.draw_hline(x0, rect.x1, y0 + 108, 2, t.ink, clip);

                let pinned = meta.is_pinned(&puzzle.id);
                let actions: [(String, &str, Option<crate::prefs::Rgb>, IndexClick); 6] = [
                    ("Open Puzzle".into(), "Start or continue solving this sheet", Some(t.accent), IndexClick::ModalOpen(idx)),
                    (
                        "Puzzle Info (Title & Metadata)".into(),
                        "Reveal title, author, source, solve time & progress (spoilers)",
                        None,
                        IndexClick::ModalPuzzleInfo(idx),
                    ),
                    (
                        if pinned { "Unpin Favorite".into() } else { "Pin Favorite".into() },
                        if pinned {
                            "Remove pin from this puzzle"
                        } else {
                            "Keep at the top of default view & under Pinned filter"
                        },
                        None,
                        IndexClick::ModalTogglePin(idx),
                    ),
                    (
                        format!("Move to Folder  (now: {})", cur_folder),
                        "File into one of your folders or Unsorted",
                        None,
                        IndexClick::ModalOpenFolderPicker(idx),
                    ),
                    (
                        if confirm_reset {
                            "Tap Again to Confirm Reset".into()
                        } else {
                            "Reset Sheet Progress".into()
                        },
                        "Wipe all squares, timer, and pencil notes on this sheet",
                        if confirm_reset { Some(t.alert) } else { None },
                        IndexClick::ModalResetSheet(idx),
                    ),
                    (
                        if confirm_remove {
                            "Tap Again to Confirm Remove".into()
                        } else {
                            "Remove from Library".into()
                        },
                        "Removes from library (solved status and stats are kept)",
                        if confirm_remove { Some(t.alert) } else { None },
                        IndexClick::ModalRemovePuzzle(idx),
                    ),
                ];

                let mut ay = y0 + 126;
                for (title, desc, fill_col, click) in actions {
                    let r = PixelRect::from_xywh(x0 + 28, ay, box_w - 56, 84);
                    if let Some(bg) = fill_col {
                        self.fill_rect(r, bg, clip);
                    } else {
                        self.stroke_rect(r, 2, t.ink, clip);
                    }
                    let inv = fill_col.is_some();
                    let row_clip = r.intersect(clip);
                    let row_max_w = (r.width() - 44).max(60) as f32;
                    let title_fit = self.fit_text_width(FontFace::Bold, 24.0, &title, row_max_w);
                    let desc_fit = self.fit_text_width(FontFace::Regular, 18.0, desc, row_max_w);
                    self.draw_text(
                        FontFace::Bold,
                        24.0,
                        &title_fit,
                        (r.x0 + 22) as f32,
                        (r.y0 + 36) as f32,
                        if inv { INK_WHITE } else { t.ink },
                        row_clip,
                    );
                    self.draw_text(
                        FontFace::Regular,
                        18.0,
                        &desc_fit,
                        (r.x0 + 22) as f32,
                        (r.y0 + 64) as f32,
                        if inv { t.on_dark_muted } else { t.muted },
                        row_clip,
                    );
                    hits.push(HitRegion { rect: r, id: click });
                    ay += 96;
                }
            }
            ManageModal::PuzzleInfo { idx: _ } => {
                let info_w = if landscape { 820 } else { box_w };
                let info_x0 = (sw - info_w) / 2;
                let row_step = if landscape { 56 } else { 64 };
                let box_h = 152 + 8 * row_step + 94;
                let y0 = (sh - box_h) / 2;
                let rect = PixelRect::from_xywh(info_x0, y0, info_w, box_h);
                self.fill_rect(rect, t.paper, clip);
                self.stroke_rect(rect, 4, t.ink, clip);
                if t.accent != t.ink {
                    self.fill_rect(
                        PixelRect::new(rect.x0 + 4, rect.y0 + 4, rect.x1 - 4, rect.y0 + 12),
                        t.accent,
                        clip,
                    );
                }

                self.draw_text(
                    FontFace::Bold,
                    22.0,
                    &format!("PUZZLE INFO   ·   #{:02}", puzzle.number),
                    (info_x0 + 34) as f32,
                    (y0 + 52) as f32,
                    t.accent,
                    clip,
                );
                let close_r = PixelRect::from_xywh(rect.x1 - 78, y0 + 22, 56, 54);
                self.stroke_rect(close_r, 2, t.ink, clip);
                self.draw_text_centered(
                    FontFace::Bold,
                    28.0,
                    "×",
                    (close_r.x0 + close_r.x1) as f32 * 0.5,
                    (close_r.y0 + close_r.y1) as f32 * 0.5,
                    t.ink,
                    clip,
                );
                hits.push(HitRegion {
                    rect: close_r,
                    id: IndexClick::CloseModal,
                });

                let title_right = (close_r.x0 - 14).max(info_x0 + 94);
                let title_fit = self.fit_text_width(
                    FontFace::Bold,
                    34.0,
                    &puzzle.title,
                    (title_right - (info_x0 + 34)).max(60) as f32,
                );
                let title_clip =
                    PixelRect::new(info_x0 + 34, y0 + 64, title_right, y0 + 124).intersect(clip);
                self.draw_text(
                    FontFace::Bold,
                    34.0,
                    &title_fit,
                    (info_x0 + 34) as f32,
                    (y0 + 106) as f32,
                    t.ink,
                    title_clip,
                );
                self.draw_hline(info_x0 + 28, rect.x1 - 28, y0 + 128, 2, t.ink, clip);

                let total_clue_ink: usize = puzzle
                    .row_clues
                    .iter()
                    .flat_map(|r| r.iter())
                    .map(|&v| v as usize)
                    .sum();
                let filled_now = doc.cells.iter().filter(|c| c.is_filled()).count();
                let pct = (filled_now * 100)
                    .checked_div(total_clue_ink)
                    .unwrap_or(0)
                    .min(100);
                let source_str = if puzzle.built_in {
                    format!("Starter Folio  ({})", puzzle.id)
                } else if let Some(num) = puzzle.id.strip_prefix("webpbn-") {
                    format!("WebPBN  #{}", num)
                } else if puzzle.id.starts_with("hanjiestar-") {
                    format!("Hanjie-Star  ({})", truncate_label(&puzzle.id, 26))
                } else if puzzle.id.starts_with("nondb-") || puzzle.id.starts_with("nonogramdb-") {
                    format!("Nonogram-DB  ({})", truncate_label(&puzzle.id, 28))
                } else {
                    format!("Local File  ({})", truncate_label(&puzzle.id, 28))
                };
                let author_str = if puzzle.author.trim().is_empty() {
                    "Unknown".to_string()
                } else {
                    truncate_label(&puzzle.author, 34)
                };
                let diff_str = match (puzzle.diff_rating, puzzle.quality_rating) {
                    (Some(d), Some(q)) => format!("{}/5  ({:.2} diff  ·  {:.2} quality)", puzzle.difficulty, d, q),
                    (Some(d), None) => format!("{}/5  ({:.2} difficulty)", puzzle.difficulty, d),
                    (None, Some(q)) => format!("{}/5  ({:.2} quality)", puzzle.difficulty, q),
                    (None, None) => format!("{}/5", puzzle.difficulty),
                };
                let folder_str = match (meta.folder_of(puzzle), meta.is_pinned(&puzzle.id)) {
                    (Some(f), true) => format!("{}   ·   Pinned Favorite", f),
                    (Some(f), false) => f.to_string(),
                    (None, true) => "Unsorted   ·   Pinned Favorite".to_string(),
                    (None, false) => "Unsorted".to_string(),
                };
                let status_str = if doc.solved {
                    format!("Solved  ({} / {} squares)", filled_now, total_clue_ink)
                } else if doc.has_any_progress() {
                    format!("In progress  —  {}%  ({} / {} squares)", pct, filled_now, total_clue_ink)
                } else {
                    format!("Unsolved  ({} squares total)", total_clue_ink)
                };
                let time_str = if doc.elapsed_secs > 0 {
                    if doc.solved {
                        if doc.checks_used == 0 {
                            format!("{}   ·   Pure Solve (0 key checks)", format_duration_exact(doc.elapsed_secs))
                        } else {
                            format!(
                                "{}   ·   {} key check{}",
                                format_duration_exact(doc.elapsed_secs),
                                doc.checks_used,
                                if doc.checks_used == 1 { "" } else { "s" }
                            )
                        }
                    } else {
                        format!("{} elapsed so far", format_duration_exact(doc.elapsed_secs))
                    }
                } else {
                    "Not timed yet".to_string()
                };
                let key_str = if puzzle.has_answer_key() {
                    "Available (Check Answer Key supported)".to_string()
                } else {
                    "Not bundled (solve by clue logic)".to_string()
                };

                let rows: [(&str, String); 8] = [
                    ("Author", author_str),
                    ("Source", source_str),
                    (
                        "Dimensions",
                        format!("{} × {}  ({} cells)", puzzle.width, puzzle.height, puzzle.width * puzzle.height),
                    ),
                    ("Rating", diff_str),
                    ("Folder", folder_str),
                    ("Progress", status_str),
                    ("Solve Time", time_str),
                    ("Answer Key", key_str),
                ];

                let mut ry = y0 + 146;
                for (i, (label, val)) in rows.iter().enumerate() {
                    if i > 0 {
                        self.draw_hline(info_x0 + 34, rect.x1 - 34, ry - 10, 1, t.light_rule, clip);
                    }
                    self.draw_text(
                        FontFace::SemiBold,
                        20.0,
                        label,
                        (info_x0 + 34) as f32,
                        (ry + 24) as f32,
                        t.muted,
                        clip,
                    );
                    let val_max_w = (rect.x1 - 34 - (info_x0 + 186)).max(60) as f32;
                    let val_fit = self.fit_text_width(FontFace::SemiBold, 21.0, val, val_max_w);
                    let val_clip = PixelRect::new(
                        info_x0 + 186,
                        ry - 6,
                        rect.x1 - 34,
                        ry + row_step,
                    )
                    .intersect(clip);
                    self.draw_text(
                        FontFace::SemiBold,
                        21.0,
                        &val_fit,
                        (info_x0 + 186) as f32,
                        (ry + 24) as f32,
                        t.ink,
                        val_clip,
                    );
                    ry += row_step;
                }

                let done_r = PixelRect::from_xywh(info_x0 + (info_w - 260) / 2, rect.y1 - 82, 260, 58);
                self.fill_rect(done_r, t.seg_active, clip);
                self.draw_text_centered(
                    FontFace::Bold,
                    23.0,
                    "Close",
                    (done_r.x0 + done_r.x1) as f32 * 0.5,
                    (done_r.y0 + done_r.y1) as f32 * 0.5,
                    INK_WHITE,
                    clip,
                );
                hits.push(HitRegion {
                    rect: done_r,
                    id: IndexClick::CloseModal,
                });
            }
            ManageModal::FolderPicker { idx, page } => {
                let idx = *idx;
                let per_page = 7usize;
                let total_pages = meta.folders.len().max(1).div_ceil(per_page);
                let cur_page = (*page).min(total_pages - 1);
                let paged = total_pages > 1;
                let start = cur_page * per_page;
                let slice = &meta.folders[start..(start + per_page).min(meta.folders.len())];
                let total_rows = 1 + slice.len();
                let pager_h = if paged { 66 } else { 0 };
                let empty_tip_h = if meta.folders.is_empty() { 40 } else { 0 };
                let box_h = (132 + total_rows as i32 * 68 + pager_h + empty_tip_h).min(sh - 64);
                let y0 = (sh - box_h) / 2;
                let rect = PixelRect::from_xywh(x0, y0, box_w, box_h);
                self.fill_rect(rect, t.paper, clip);
                self.stroke_rect(rect, 4, t.ink, clip);

                self.draw_text(
                    FontFace::Bold,
                    28.0,
                    &format!("Move #{:02} to Folder", puzzle.number),
                    (x0 + 32) as f32,
                    (y0 + 52) as f32,
                    t.ink,
                    clip,
                );
                let close_r = PixelRect::from_xywh(rect.x1 - 74, y0 + 16, 52, 46);
                self.stroke_rect(close_r, 2, t.ink, clip);
                self.draw_text_centered(
                    FontFace::Bold,
                    24.0,
                    "×",
                    (close_r.x0 + close_r.x1) as f32 * 0.5,
                    (close_r.y0 + close_r.y1) as f32 * 0.5,
                    t.ink,
                    clip,
                );
                hits.push(HitRegion {
                    rect: close_r,
                    id: IndexClick::CloseModal,
                });
                self.draw_hline(x0, rect.x1, y0 + 78, 2, t.ink, clip);

                let current = meta.folder_of(puzzle);
                let mut fy = y0 + 94;

                let unsorted_sel = current.is_none();
                let ur = PixelRect::from_xywh(x0 + 28, fy, box_w - 56, 56);
                if unsorted_sel {
                    self.fill_rect(ur, t.seg_active, clip);
                } else {
                    self.stroke_rect(ur, 2, t.ink, clip);
                }
                self.draw_text(
                    FontFace::SemiBold,
                    23.0,
                    "Unsorted (No Folder)",
                    (ur.x0 + 22) as f32,
                    (ur.y0 + 36) as f32,
                    if unsorted_sel { INK_WHITE } else { t.ink },
                    clip,
                );
                hits.push(HitRegion {
                    rect: ur,
                    id: IndexClick::ModalAssignFolder(idx, None),
                });
                fy += 68;

                let list_lim = rect.y1 - pager_h - 8;
                for fname in slice {
                    if fy + 56 > list_lim {
                        break;
                    }
                    let sel = current == Some(fname.as_str());
                    let r = PixelRect::from_xywh(x0 + 28, fy, box_w - 56, 56);
                    if sel {
                        self.fill_rect(r, t.seg_active, clip);
                    } else {
                        self.stroke_rect(r, 2, t.ink, clip);
                    }
                    let f_fit = self.fit_text_width(
                        FontFace::SemiBold,
                        23.0,
                        fname,
                        (r.width() - 44).max(40) as f32,
                    );
                    self.draw_text(
                        FontFace::SemiBold,
                        23.0,
                        &f_fit,
                        (r.x0 + 22) as f32,
                        (r.y0 + 36) as f32,
                        if sel { INK_WHITE } else { t.ink },
                        r.intersect(clip),
                    );
                    hits.push(HitRegion {
                        rect: r,
                        id: IndexClick::ModalAssignFolder(idx, Some(fname.clone())),
                    });
                    fy += 68;
                }

                if paged {
                    self.draw_modal_folder_pager(rect, cur_page, total_pages, hits, clip);
                } else if meta.folders.is_empty() {
                    self.draw_text(
                        FontFace::Regular,
                        19.0,
                        "Tip: Create folders anytime from the Folders button on the main screen.",
                        (x0 + 30) as f32,
                        (rect.y1 - 20) as f32,
                        t.muted,
                        clip,
                    );
                }
            }
            ManageModal::FolderActions { .. }
            | ManageModal::BulkActions { .. }
            | ManageModal::BulkFolderPicker { .. } => {}
        }
    }

    fn draw_modal_folder_pager(
        &mut self,
        rect: PixelRect,
        cur_page: usize,
        total_pages: usize,
        hits: &mut Vec<HitRegion<IndexClick>>,
        clip: PixelRect,
    ) {
        let t = self.theme;
        let py = rect.y1 - 62;
        let btn_w = 136;
        let btn_h = 46;
        let has_prev = cur_page > 0;
        let has_next = cur_page + 1 < total_pages;

        let prev_r = PixelRect::from_xywh(rect.x0 + 28, py, btn_w, btn_h);
        self.stroke_rect(prev_r, 2, if has_prev { t.ink } else { t.light_rule }, clip);
        self.draw_text_centered(
            FontFace::SemiBold,
            20.0,
            "Prev",
            (prev_r.x0 + prev_r.x1) as f32 * 0.5,
            (prev_r.y0 + prev_r.y1) as f32 * 0.5,
            if has_prev { t.ink } else { t.muted },
            clip,
        );
        if has_prev {
            hits.push(HitRegion {
                rect: prev_r,
                id: IndexClick::ModalFolderPage(-1),
            });
        }

        self.draw_text_centered(
            FontFace::Medium,
            20.0,
            &format!("Page {} / {}", cur_page + 1, total_pages),
            (rect.x0 + rect.x1) as f32 * 0.5,
            (py + btn_h / 2) as f32,
            t.muted,
            clip,
        );

        let next_r = PixelRect::from_xywh(rect.x1 - 28 - btn_w, py, btn_w, btn_h);
        self.stroke_rect(next_r, 2, if has_next { t.ink } else { t.light_rule }, clip);
        self.draw_text_centered(
            FontFace::SemiBold,
            20.0,
            "Next",
            (next_r.x0 + next_r.x1) as f32 * 0.5,
            (next_r.y0 + next_r.y1) as f32 * 0.5,
            if has_next { t.ink } else { t.muted },
            clip,
        );
        if has_next {
            hits.push(HitRegion {
                rect: next_r,
                id: IndexClick::ModalFolderPage(1),
            });
        }
    }

    // =========================================================================
    // FOLDERS / COLLECTIONS MANAGER SCREEN (E-BOOK SHELVES)
    // =========================================================================

    #[allow(clippy::too_many_arguments)]
    pub fn render_folders_page(
        &mut self,
        puzzles: &[Puzzle],
        meta: &LibraryMeta,
        active_folder: &FolderFilter,
        active_status: LocalStatusFilter,
        folders_page: usize,
        confirm_delete_folder: Option<&str>,
        prompt: Option<&FolderPrompt>,
        keyboard_layer: KeyboardLayer,
    ) -> Vec<HitRegion<FoldersClick>> {
        self.clear_paper();
        let t = self.theme;
        let full = self.full_rect();
        let sw = self.width as i32;
        let sh = self.height as i32;
        let landscape = self.is_landscape();
        let mut hits = Vec::new();

        // Unified hardware top bar
        let hdr_h = if landscape { 72 } else { 76 };
        let mid_y = hdr_h as f32 * 0.5;
        let back_rect = PixelRect::from_xywh(0, 0, 176, hdr_h);
        self.draw_back_chevron(28.0, mid_y, t.ink, full);
        self.draw_text(FontFace::SemiBold, 27.0, "Back", 48.0, mid_y + 10.0, t.ink, full);
        hits.push(HitRegion {
            rect: back_rect,
            id: FoldersClick::Back,
        });

        self.draw_text_centered(
            FontFace::Bold,
            31.0,
            "Folders",
            sw as f32 * 0.5,
            mid_y,
            t.ink,
            full,
        );

        let new_btn = PixelRect::from_xywh(sw - 224, (hdr_h - 46) / 2, 188, 46);
        self.fill_rect(new_btn, t.accent, full);
        self.draw_text_centered(
            FontFace::Bold,
            21.0,
            "+ New Folder",
            (new_btn.x0 + new_btn.x1) as f32 * 0.5,
            (new_btn.y0 + new_btn.y1) as f32 * 0.5,
            INK_WHITE,
            full,
        );
        hits.push(HitRegion {
            rect: new_btn,
            id: FoldersClick::StartNewFolder,
        });

        self.draw_hline(0, sw, hdr_h - 2, 2, t.ink, full);

        let pinned_cnt = puzzles.iter().filter(|p| meta.is_pinned(&p.id)).count();
        let unsorted_cnt = puzzles.iter().filter(|p| meta.folder_of(p).is_none()).count();
        let is_pinned_view = *active_folder == FolderFilter::All && active_status == LocalStatusFilter::Pinned;

        let builtins: [(&str, usize, bool, FoldersClick); 3] = [
            (
                "All Puzzles",
                puzzles.len(),
                *active_folder == FolderFilter::All && !is_pinned_view,
                FoldersClick::SelectAll,
            ),
            ("Pinned Favorites", pinned_cnt, is_pinned_view, FoldersClick::SelectPinned),
            (
                "Unsorted",
                unsorted_cnt,
                *active_folder == FolderFilter::Unsorted,
                FoldersClick::SelectUnsorted,
            ),
        ];

        let kb_top = self.keyboard_top_y();
        let prompt_y = kb_top - 144;
        let list_bottom = if prompt.is_some() { prompt_y - 12 } else { sh - 92 };

        let (builtin_x, builtin_w, user_x, user_w, mut user_y) = if landscape {
            let lx = 36;
            let lw = 540;
            let rx = lx + lw + 48;
            let rw = sw - 36 - rx;
            self.draw_vline(lx + lw + 24, hdr_h + 22, list_bottom, 2, t.light_rule, full);
            (lx, lw, rx, rw, hdr_h + 24)
        } else {
            (36, sw - 72, 36, sw - 72, 100 + 3 * 90 + 18)
        };

        let mut by = hdr_h + 24;
        for (lbl, cnt, selected, click) in builtins {
            let r = PixelRect::from_xywh(builtin_x, by, builtin_w, 74);
            if selected {
                self.fill_rect(r, t.seg_active, full);
                if t.accent != t.seg_active {
                    self.fill_rect(PixelRect::new(r.x0, r.y0, r.x0 + 8, r.y1), t.accent, full);
                }
            } else {
                self.stroke_rect(r, 2, t.ink, full);
            }
            self.draw_text(
                FontFace::Bold,
                25.0,
                lbl,
                (r.x0 + 26) as f32,
                (r.y0 + 46) as f32,
                if selected { INK_WHITE } else { t.ink },
                full,
            );
            self.draw_text_right(
                FontFace::Medium,
                22.0,
                &format!("{} puzzle{}", cnt, if cnt == 1 { "" } else { "s" }),
                (r.x1 - 24) as f32,
                (r.y0 + 46) as f32,
                if selected { t.on_dark_muted } else { t.muted },
                full,
            );
            hits.push(HitRegion { rect: r, id: click });
            by += 90;
        }

        // User-created folders (+ USB subfolders in data/library/)
        self.draw_text(FontFace::Bold, 21.0, "YOUR FOLDERS", user_x as f32, (user_y + 20) as f32, t.muted, full);
        self.draw_hline(user_x, user_x + user_w, user_y + 34, 2, t.ink, full);
        user_y += 52;

        if meta.folders.is_empty() {
            self.draw_text(
                FontFace::Regular,
                21.0,
                "No folders yet. Tap '+ New Folder' above, or add subfolders over USB.",
                user_x as f32,
                (user_y + 40) as f32,
                t.muted,
                full,
            );
        } else {
            let max_fit = ((list_bottom - user_y) / 86).max(1) as usize;
            let needs_pager = prompt.is_none() && meta.folders.len() > max_fit;
            let pager_h = if needs_pager { 62 } else { 0 };
            let per_page = (((list_bottom - pager_h) - user_y) / 86).max(1) as usize;
            let total_pages = meta.folders.len().max(1).div_ceil(per_page);
            let cur_page = folders_page.min(total_pages - 1);
            let start = cur_page * per_page;
            let page_slice = &meta.folders[start..(start + per_page).min(meta.folders.len())];

            for fname in page_slice {
                if user_y + 74 > list_bottom - pager_h {
                    break;
                }
                let cnt = puzzles
                    .iter()
                    .filter(|p| meta.folder_of(p) == Some(fname.as_str()))
                    .count();
                let selected = *active_folder == FolderFilter::Named(fname.clone());

                let open_w = (user_w - 298).max(200);
                let open_r = PixelRect::from_xywh(user_x, user_y, open_w, 72);
                if selected {
                    self.fill_rect(open_r, t.seg_active, full);
                    if t.accent != t.seg_active {
                        self.fill_rect(PixelRect::new(open_r.x0, open_r.y0, open_r.x0 + 8, open_r.y1), t.accent, full);
                    }
                } else {
                    self.stroke_rect(open_r, 2, t.ink, full);
                }
                let cnt_lbl = format!("{}", cnt);
                let cnt_w = self.measure_text(FontFace::Medium, 21.0, &cnt_lbl);
                let name_max_w = (open_r.width() as f32 - 26.0 - 22.0 - 14.0 - cnt_w).max(40.0);
                let name_fit = self.fit_text_width(FontFace::Bold, 25.0, fname, name_max_w);
                self.draw_text(
                    FontFace::Bold,
                    25.0,
                    &name_fit,
                    (open_r.x0 + 26) as f32,
                    (open_r.y0 + 45) as f32,
                    if selected { INK_WHITE } else { t.ink },
                    open_r.intersect(full),
                );
                self.draw_text_right(
                    FontFace::Medium,
                    21.0,
                    &cnt_lbl,
                    (open_r.x1 - 22) as f32,
                    (open_r.y0 + 45) as f32,
                    if selected { t.on_dark_muted } else { t.muted },
                    full,
                );
                hits.push(HitRegion {
                    rect: open_r,
                    id: FoldersClick::SelectNamed(fname.clone()),
                });

                let ren_r = PixelRect::from_xywh(open_r.x1 + 12, user_y, 138, 72);
                self.stroke_rect(ren_r, 2, t.ink, full);
                self.draw_text_centered(
                    FontFace::SemiBold,
                    21.0,
                    "Rename",
                    (ren_r.x0 + ren_r.x1) as f32 * 0.5,
                    (ren_r.y0 + ren_r.y1) as f32 * 0.5,
                    t.ink,
                    full,
                );
                hits.push(HitRegion {
                    rect: ren_r,
                    id: FoldersClick::StartRenameFolder(fname.clone()),
                });

                let del_r = PixelRect::from_xywh(ren_r.x1 + 12, user_y, 136, 72);
                let confirming_del = confirm_delete_folder == Some(fname.as_str());
                if confirming_del {
                    self.fill_rect(del_r, t.alert, full);
                } else {
                    self.stroke_rect(del_r, 2, t.ink, full);
                }
                self.draw_text_centered(
                    FontFace::SemiBold,
                    21.0,
                    if confirming_del { "Confirm?" } else { "Delete" },
                    (del_r.x0 + del_r.x1) as f32 * 0.5,
                    (del_r.y0 + del_r.y1) as f32 * 0.5,
                    if confirming_del { INK_WHITE } else { t.ink },
                    full,
                );
                hits.push(HitRegion {
                    rect: del_r,
                    id: FoldersClick::DeleteFolder(fname.clone()),
                });

                user_y += 86;
            }

            if needs_pager {
                let py = list_bottom - 54;
                let btn_w = 148;
                let btn_h = 48;
                let has_prev = cur_page > 0;
                let has_next = cur_page + 1 < total_pages;

                let prev_r = PixelRect::from_xywh(user_x, py, btn_w, btn_h);
                self.stroke_rect(prev_r, 2, if has_prev { t.ink } else { t.light_rule }, full);
                self.draw_text_centered(
                    FontFace::SemiBold,
                    20.0,
                    "Prev",
                    (prev_r.x0 + prev_r.x1) as f32 * 0.5,
                    (prev_r.y0 + prev_r.y1) as f32 * 0.5,
                    if has_prev { t.ink } else { t.muted },
                    full,
                );
                if has_prev {
                    hits.push(HitRegion {
                        rect: prev_r,
                        id: FoldersClick::PrevPage,
                    });
                }

                self.draw_text_centered(
                    FontFace::Medium,
                    20.0,
                    &format!("Page {} / {}", cur_page + 1, total_pages),
                    (user_x + user_w / 2) as f32,
                    (py + btn_h / 2) as f32,
                    t.muted,
                    full,
                );

                let next_r = PixelRect::from_xywh(user_x + user_w - btn_w, py, btn_w, btn_h);
                self.stroke_rect(next_r, 2, if has_next { t.ink } else { t.light_rule }, full);
                self.draw_text_centered(
                    FontFace::SemiBold,
                    20.0,
                    "Next",
                    (next_r.x0 + next_r.x1) as f32 * 0.5,
                    (next_r.y0 + next_r.y1) as f32 * 0.5,
                    if has_next { t.ink } else { t.muted },
                    full,
                );
                if has_next {
                    hits.push(HitRegion {
                        rect: next_r,
                        id: FoldersClick::NextPage,
                    });
                }
            }
        }

        // Inline Folder Name Input + Unified Keyboard when Creating / Renaming
        if let Some(p) = prompt {
            hits.clear();
            let (title, val) = match p {
                FolderPrompt::Creating { text } => ("New Folder Name", text.as_str()),
                FolderPrompt::Renaming { old_name, text } => {
                    let _ = old_name;
                    ("Rename Folder", text.as_str())
                }
            };
            let box_y = prompt_y;
            self.fill_rect(PixelRect::new(0, box_y, sw, sh), t.paper, full);
            self.draw_hline(0, sw, box_y, 3, t.ink, full);

            self.draw_text(FontFace::Bold, 25.0, title, 36.0, (box_y + 42) as f32, t.ink, full);
            let input_r = PixelRect::from_xywh(36, box_y + 60, sw - 360, 56);
            self.stroke_rect(input_r, 3, t.accent, full);
            self.draw_text(
                FontFace::SemiBold,
                25.0,
                &format!("{}|", val),
                (input_r.x0 + 18) as f32,
                (input_r.y0 + 38) as f32,
                t.ink,
                input_r,
            );

            let cancel_r = PixelRect::from_xywh(input_r.x1 + 12, box_y + 60, 134, 56);
            self.stroke_rect(cancel_r, 2, t.ink, full);
            self.draw_text_centered(
                FontFace::SemiBold,
                21.0,
                "Cancel",
                (cancel_r.x0 + cancel_r.x1) as f32 * 0.5,
                (cancel_r.y0 + cancel_r.y1) as f32 * 0.5,
                t.ink,
                full,
            );
            hits.push(HitRegion {
                rect: cancel_r,
                id: FoldersClick::CancelName,
            });

            let save_r = PixelRect::from_xywh(cancel_r.x1 + 12, box_y + 60, 130, 56);
            self.fill_rect(save_r, t.accent, full);
            self.draw_text_centered(
                FontFace::Bold,
                21.0,
                "Save",
                (save_r.x0 + save_r.x1) as f32 * 0.5,
                (save_r.y0 + save_r.y1) as f32 * 0.5,
                INK_WHITE,
                full,
            );
            hits.push(HitRegion {
                rect: save_r,
                id: FoldersClick::SubmitName,
            });

            self.render_keyboard(
                kb_top,
                false,
                keyboard_layer,
                "Save",
                FoldersClick::KeyChar,
                FoldersClick::ClearName,
                FoldersClick::ToggleShift,
                None,
                FoldersClick::KeyBackspace,
                FoldersClick::CancelName,
                FoldersClick::SubmitName,
                &mut hits,
                full,
            );
        } else {
            self.draw_hline(36, sw - 36, sh - 82, 2, t.ink, full);
            self.draw_text(
                FontFace::Regular,
                20.0,
                "Deleting a folder here keeps its puzzles and moves them to Unsorted.",
                36.0,
                (sh - 36) as f32,
                t.muted,
                full,
            );
        }

        hits
    }

    /// Repaints ONLY the Folder Name text box in place on each keystroke without re-rasterizing
    /// the folder list or the 5-row on-screen keyboard.
    pub fn render_folder_prompt_input_only(&mut self, val: &str) {
        let t = self.theme;
        let full = self.full_rect();
        let sw = self.width as i32;
        let kb_top = self.keyboard_top_y();
        let box_y = kb_top - 144;
        let input_r = PixelRect::from_xywh(36, box_y + 60, sw - 360, 56);
        self.fill_rect(input_r, t.paper, full);
        self.stroke_rect(input_r, 3, t.accent, full);
        self.draw_text(
            FontFace::SemiBold,
            25.0,
            &format!("{}|", val),
            (input_r.x0 + 18) as f32,
            (input_r.y0 + 38) as f32,
            t.ink,
            input_r,
        );
    }
}
