use crate::layout::PixelRect;
use crate::render::{FontFace, HitRegion, Renderer, INK_WHITE};
use crate::stats::{
    format_duration_exact, format_duration_kpi, LocalDateTime, StatsLedger, StatsScope,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatsClick {
    Back,
    SetScope(StatsScope),
}

impl Renderer {
    /// Renders the Statistics screen in both Portrait (`1264 × 1680`)
    /// and dedicated 2-column Landscape (`1680 × 1264`) layouts.
    pub fn render_stats_page(
        &mut self,
        ledger: &StatsLedger,
        scope: StatsScope,
        today: &LocalDateTime,
    ) -> Vec<HitRegion<StatsClick>> {
        self.clear_paper();
        let t = self.theme;
        let full = self.full_rect();
        let sw = self.width as i32;
        let sh = self.height as i32;
        let landscape = self.is_landscape();
        let mut hits = Vec::new();

        let summary = ledger.summarize(scope, today);

        // 1. Unified Hardware Top Bar
        let hdr_h = if landscape { 72 } else { 84 };
        let mid_y = hdr_h as f32 * 0.5;
        let back_rect = PixelRect::from_xywh(0, 0, 204, hdr_h);
        self.draw_back_chevron(28.0, mid_y, t.ink, full);
        self.draw_text(FontFace::SemiBold, 28.0, "Back", 50.0, mid_y + 10.0, t.ink, full);
        hits.push(HitRegion {
            rect: back_rect,
            id: StatsClick::Back,
        });

        self.draw_text_centered(
            FontFace::Bold,
            if landscape { 30.0 } else { 32.0 },
            "Statistics",
            sw as f32 * 0.5,
            mid_y,
            t.ink,
            full,
        );

        // Top-right Scope Segmented Switch: [ All Time | 30 Days ]
        let seg_h = if landscape { 46 } else { 52 };
        let seg_y = (hdr_h - seg_h) / 2;
        let seg_total_w = 296;
        let seg_x0 = sw - 36 - seg_total_w;
        let half_w = seg_total_w / 2;
        for (i, sc) in [StatsScope::AllTime, StatsScope::Last30Days]
            .into_iter()
            .enumerate()
        {
            let rx = seg_x0 + i as i32 * half_w;
            let rw = if i == 1 {
                (seg_x0 + seg_total_w) - rx
            } else {
                half_w + 1
            };
            let r = PixelRect::from_xywh(rx, seg_y, rw, seg_h);
            let sel = sc == scope;
            if sel {
                self.fill_rect(r, t.seg_active, full);
                if t.accent != t.seg_active {
                    self.fill_rect(PixelRect::new(r.x0, r.y1 - 4, r.x1, r.y1), t.accent, full);
                }
            } else {
                self.stroke_rect(r, 2, t.ink, full);
            }
            self.draw_text_centered(
                FontFace::Bold,
                20.0,
                sc.label(),
                (r.x0 + r.x1) as f32 * 0.5,
                (r.y0 + r.y1) as f32 * 0.5 - if sel && t.accent != t.seg_active { 1.0 } else { 0.0 },
                if sel { INK_WHITE } else { t.ink },
                full,
            );
            hits.push(HitRegion {
                rect: r,
                id: StatsClick::SetScope(sc),
            });
        }
        self.draw_hline(0, sw, hdr_h - 2, 2, t.ink, full);

        // 2. KPI Strip — 4 summary boxes across full width
        let margin = 36;
        let kpi_y = hdr_h + if landscape { 18 } else { 24 };
        let kpi_h = if landscape { 126 } else { 142 };
        let kpi_gap = 18;
        let kpi_total_w = sw - margin * 2;
        let kpi_w = (kpi_total_w - kpi_gap * 3) / 4;

        let solved_sub = if summary.total_completions > summary.unique_solved {
            format!("{} total completions", summary.total_completions)
        } else if summary.total_squares_filled > 0 {
            format!("{} squares filled", summary.total_squares_filled)
        } else {
            "Unique puzzles".into()
        };
        let time_sub = if let Some(avg_secs) = summary.solved_avg_secs {
            format!("Avg {} / solved", format_duration_kpi(avg_secs))
        } else {
            "Active solving time".into()
        };
        let pure_val = if summary.unique_solved > 0 {
            format!("{}%", summary.pure_pct)
        } else {
            "—".into()
        };
        let pure_sub = format!("{} / {} without key", summary.pure_count, summary.unique_solved);
        let streak_sub = if summary.longest_streak > 0 {
            format!(
                "Streak {}d  ·  Best {}d",
                summary.current_streak, summary.longest_streak
            )
        } else {
            "Days active".into()
        };

        let kpis: [(&str, String, String, bool); 4] = [
            ("SOLVED", summary.unique_solved.to_string(), solved_sub, false),
            (
                "TOTAL TIME",
                format_duration_kpi(summary.total_active_secs),
                time_sub,
                false,
            ),
            ("PURE SOLVES", pure_val, pure_sub, summary.unique_solved > 0),
            (
                "ACTIVE DAYS",
                summary.active_days.to_string(),
                streak_sub,
                false,
            ),
        ];

        for (i, (label, val, sub, use_accent)) in kpis.into_iter().enumerate() {
            let x0 = margin + i as i32 * (kpi_w + kpi_gap);
            let w = if i == 3 {
                (margin + kpi_total_w) - x0
            } else {
                kpi_w
            };
            let box_r = PixelRect::from_xywh(x0, kpi_y, w, kpi_h);
            self.stroke_rect(box_r, 2, t.ink, full);
            if use_accent && t.accent != t.ink {
                self.fill_rect(
                    PixelRect::new(box_r.x0 + 2, box_r.y0 + 2, box_r.x1 - 2, box_r.y0 + 7),
                    t.accent,
                    full,
                );
            }
            self.draw_text(
                FontFace::Bold,
                17.0,
                label,
                (box_r.x0 + 20) as f32,
                (box_r.y0 + 30) as f32,
                t.muted,
                box_r,
            );
            self.draw_text(
                FontFace::Bold,
                if landscape { 40.0 } else { 44.0 },
                &val,
                (box_r.x0 + 20) as f32,
                (box_r.y0 + if landscape { 80 } else { 88 }) as f32,
                if use_accent { t.accent } else { t.ink },
                box_r,
            );
            let sub_fit = self.fit_text_width(
                FontFace::Medium,
                18.0,
                &sub,
                (box_r.width() - 32).max(40) as f32,
            );
            let sub_clip =
                PixelRect::new(box_r.x0 + 20, box_r.y0, box_r.x1 - 12, box_r.y1).intersect(full);
            self.draw_text(
                FontFace::Medium,
                18.0,
                &sub_fit,
                (box_r.x0 + 20) as f32,
                (box_r.y1 - 16) as f32,
                t.muted,
                sub_clip,
            );
        }

        let body_top = kpi_y + kpi_h + if landscape { 26 } else { 32 };
        let body_bottom = sh - 32;

        if landscape {
            // Dedicated 2-Column Landscape Split (`1680 × 1264`):
            // Left column: Performance by Grid Size + 12-Week Activity Matrix
            // Right column: Recent Completions & Personal Bests
            let left_x = margin;
            let left_w = 884;
            let right_x = left_x + left_w + 44;
            let right_w = (sw - margin) - right_x;

            self.draw_vline(left_x + left_w + 22, body_top, body_bottom, 2, t.light_rule, full);

            let after_table = self.draw_stats_size_table(
                left_x,
                body_top,
                left_w,
                &summary.band_rows,
                true,
                full,
            );
            self.draw_stats_activity_matrix(
                left_x,
                after_table + 26,
                left_w,
                &summary.activity_84,
                today,
                true,
                full,
            );
            self.draw_stats_recent_list(
                right_x,
                body_top,
                right_w,
                body_bottom,
                &summary.recent_solves,
                true,
                full,
            );
        } else {
            // Portrait Editorial Sheet (`1264 × 1680`): 3 stacked zones below KPIs
            let full_w = sw - margin * 2;
            let after_table = self.draw_stats_size_table(
                margin,
                body_top,
                full_w,
                &summary.band_rows,
                false,
                full,
            );
            let after_matrix = self.draw_stats_activity_matrix(
                margin,
                after_table + 34,
                full_w,
                &summary.activity_84,
                today,
                false,
                full,
            );
            self.draw_stats_recent_list(
                margin,
                after_matrix + 34,
                full_w,
                body_bottom,
                &summary.recent_solves,
                false,
                full,
            );
        }

        hits
    }

    fn draw_stats_size_table(
        &mut self,
        x0: i32,
        y0: i32,
        w: i32,
        rows: &[crate::stats::BandStatRow],
        compact: bool,
        clip: PixelRect,
    ) -> i32 {
        let t = self.theme;
        self.draw_text(
            FontFace::Bold,
            20.0,
            "PERFORMANCE BY GRID SIZE",
            x0 as f32,
            (y0 + 20) as f32,
            t.muted,
            clip,
        );
        self.draw_hline(x0, x0 + w, y0 + 32, 2, t.ink, clip);

        let hdr_y = y0 + 42;
        let hdr_h = 38;
        let hdr_r = PixelRect::from_xywh(x0, hdr_y, w, hdr_h);
        self.fill_rect(hdr_r, t.zebra, clip);

        let col_size = x0 + 16;
        let col_solved = x0 + (w * 36) / 100;
        let col_avg = x0 + (w * 54) / 100;
        let col_best = x0 + (w * 74) / 100;
        let col_pace = x0 + w - 16;

        let hdr_base = (hdr_y + 26) as f32;
        self.draw_text(FontFace::Bold, 18.0, "SIZE", col_size as f32, hdr_base, t.ink, clip);
        self.draw_text_right(FontFace::Bold, 18.0, "SOLVED", col_solved as f32, hdr_base, t.ink, clip);
        self.draw_text_right(FontFace::Bold, 18.0, "AVG", col_avg as f32, hdr_base, t.ink, clip);
        self.draw_text_right(FontFace::Bold, 18.0, "BEST", col_best as f32, hdr_base, t.ink, clip);
        self.draw_text_right(
            FontFace::Bold,
            18.0,
            "PACE / 100",
            col_pace as f32,
            hdr_base,
            t.ink,
            clip,
        );

        let row_h = if compact { 52 } else { 56 };
        let mut y = hdr_y + hdr_h;
        for (i, row) in rows.iter().enumerate() {
            if i > 0 {
                self.draw_hline(x0, x0 + w, y, 1, t.light_rule, clip);
            }
            let by = (y + row_h / 2 + 7) as f32;
            let active = row.solved > 0;
            let fg = if active { t.ink } else { t.muted };

            self.draw_text(
                FontFace::SemiBold,
                21.0,
                if compact {
                    row.band.short_label()
                } else {
                    row.band.label()
                },
                col_size as f32,
                by,
                fg,
                clip,
            );
            self.draw_text_right(
                FontFace::Bold,
                21.0,
                &row.solved.to_string(),
                col_solved as f32,
                by,
                fg,
                clip,
            );
            let avg_s = row
                .avg_secs
                .map(format_duration_exact)
                .unwrap_or_else(|| "—".into());
            self.draw_text_right(FontFace::Medium, 20.0, &avg_s, col_avg as f32, by, fg, clip);

            let best_s = row
                .best_secs
                .map(format_duration_exact)
                .unwrap_or_else(|| "—".into());
            self.draw_text_right(
                FontFace::Bold,
                20.0,
                &best_s,
                col_best as f32,
                by,
                if row.best_secs.is_some() { t.accent } else { t.muted },
                clip,
            );

            let pace_s = row
                .pace_per_100_secs
                .map(format_duration_exact)
                .unwrap_or_else(|| "—".into());
            self.draw_text_right(FontFace::Medium, 20.0, &pace_s, col_pace as f32, by, t.muted, clip);

            y += row_h;
        }
        self.draw_hline(x0, x0 + w, y, 2, t.ink, clip);
        y
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_stats_activity_matrix(
        &mut self,
        x0: i32,
        y0: i32,
        w: i32,
        days_84: &[crate::stats::ActivityDay],
        today: &LocalDateTime,
        compact: bool,
        clip: PixelRect,
    ) -> i32 {
        let t = self.theme;
        self.draw_text(
            FontFace::Bold,
            20.0,
            "12-WEEK ACTIVITY",
            x0 as f32,
            (y0 + 20) as f32,
            t.muted,
            clip,
        );
        self.draw_text_right(
            FontFace::Medium,
            18.0,
            &format!("Ending {}", today.date_key()),
            (x0 + w) as f32,
            (y0 + 20) as f32,
            t.muted,
            clip,
        );
        self.draw_hline(x0, x0 + w, y0 + 32, 2, t.ink, clip);

        // 12 columns (weeks) × 7 rows (Mon..Sun)
        let label_w = 54;
        let gap = if compact { 8 } else { 10 };
        let grid_avail_w = (w - label_w).max(200);
        let cell_w = ((grid_avail_w - gap * 11) / 12).clamp(24, 96);
        let cell_h = if compact { 32 } else { 36 };
        let grid_w = cell_w * 12 + gap * 11;
        let gx0 = x0 + label_w + (grid_avail_w - grid_w) / 2;
        let gy0 = y0 + 48;

        let day_labels = ["Mon", "", "Wed", "", "Fri", "", "Sun"];
        for (row, &lbl) in day_labels.iter().enumerate() {
            if !lbl.is_empty() {
                let cy = gy0 + row as i32 * (cell_h + gap) + cell_h / 2 + 6;
                self.draw_text(FontFace::Medium, 17.0, lbl, x0 as f32, cy as f32, t.muted, clip);
            }
        }

        for (idx, day) in days_84.iter().take(84).enumerate() {
            let week = (idx / 7) as i32;
            let dow = (idx % 7) as i32;
            let cx = gx0 + week * (cell_w + gap);
            let cy = gy0 + dow * (cell_h + gap);
            let r = PixelRect::from_xywh(cx, cy, cell_w, cell_h);

            if day.is_future {
                self.stroke_rect(r, 1, t.zebra, clip);
                continue;
            }
            if day.puzzles_solved >= 3 {
                self.fill_rect(r, t.accent, clip);
            } else if day.puzzles_solved == 2 {
                self.fill_rect(r, t.ink, clip);
            } else if day.puzzles_solved == 1 {
                self.fill_rect(r, t.graphite, clip);
            } else if day.active_secs >= 30 {
                self.fill_rect(r, t.zebra, clip);
                self.stroke_rect(r, 1, t.ink, clip);
            } else {
                self.stroke_rect(r, 1, t.light_rule, clip);
            }
        }

        let grid_bottom = gy0 + 7 * cell_h + 6 * gap;

        // Crisp paper-print legend row right under the matrix
        let leg_y = grid_bottom + 14;
        let sw = 20;
        let items: [(&str, Option<crate::prefs::Rgb>, crate::prefs::Rgb); 5] = [
            ("None", None, t.light_rule),
            ("Active", Some(t.zebra), t.ink),
            ("1 Solved", Some(t.graphite), t.graphite),
            ("2", Some(t.ink), t.ink),
            ("3+", Some(t.accent), t.accent),
        ];
        let mut lx = gx0;
        for (lbl, fill_c, border_c) in items {
            let sq = PixelRect::from_xywh(lx, leg_y, sw, sw);
            if let Some(fc) = fill_c {
                self.fill_rect(sq, fc, clip);
            }
            self.stroke_rect(sq, 1, border_c, clip);
            self.draw_text(
                FontFace::Medium,
                16.0,
                lbl,
                (sq.x1 + 8) as f32,
                (leg_y + 16) as f32,
                t.muted,
                clip,
            );
            let tw = self.measure_text(FontFace::Medium, 16.0, lbl).ceil() as i32;
            lx = sq.x1 + 8 + tw + 24;
        }

        leg_y + 28
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_stats_recent_list(
        &mut self,
        x0: i32,
        y0: i32,
        w: i32,
        bottom_limit: i32,
        recent: &[crate::stats::SolveRecord],
        compact: bool,
        clip: PixelRect,
    ) {
        let t = self.theme;
        self.draw_text(
            FontFace::Bold,
            20.0,
            "RECENT COMPLETIONS",
            x0 as f32,
            (y0 + 20) as f32,
            t.muted,
            clip,
        );
        self.draw_hline(x0, x0 + w, y0 + 32, 2, t.ink, clip);

        let list_y = y0 + 44;
        if recent.is_empty() {
            self.draw_text_centered(
                FontFace::Medium,
                22.0,
                "Complete a puzzle to start tracking your stats.",
                (x0 + w / 2) as f32,
                ((list_y + bottom_limit) / 2) as f32,
                t.muted,
                clip,
            );
            return;
        }

        let row_h = if compact { 76 } else { 78 };
        let max_rows = ((bottom_limit - list_y) / row_h).max(1) as usize;

        for (i, rec) in recent.iter().take(max_rows).enumerate() {
            let ry = list_y + i as i32 * row_h;
            if i > 0 {
                self.draw_hline(x0, x0 + w, ry, 1, t.light_rule, clip);
            }
            let display_secs = if rec.last_solve_secs > 0 {
                rec.last_solve_secs
            } else {
                rec.best_solve_secs
            };
            let time_str = if display_secs > 0 {
                format_duration_exact(display_secs)
            } else {
                "—".into()
            };
            let time_w = self.measure_text(FontFace::Bold, 24.0, &time_str);
            let latest_pure = if rec.solve_count <= 1 {
                rec.pure_solve
            } else {
                rec.last_pure
            };

            let title_right = (x0 + w - 8) - time_w.ceil() as i32 - 12;
            let title_max_w = ((w - 16) as f32 - time_w - 16.0).max(40.0);
            let title_fit = self.fit_text_width(FontFace::Bold, 22.0, &rec.title, title_max_w);
            let title_clip =
                PixelRect::new(x0 + 8, ry, title_right.max(x0 + 8), ry + row_h).intersect(clip);
            self.draw_text(
                FontFace::Bold,
                22.0,
                &title_fit,
                (x0 + 8) as f32,
                (ry + 32) as f32,
                t.ink,
                title_clip,
            );

            let meta_line = if rec.solve_count > 1 {
                if rec.best_solve_secs > 0 && rec.best_solve_secs < display_secs {
                    format!(
                        "{}×{}  ·  {}  ·  {}  ({}× · best {})",
                        rec.width,
                        rec.height,
                        rec.source,
                        rec.last_solved_date,
                        rec.solve_count,
                        format_duration_exact(rec.best_solve_secs)
                    )
                } else {
                    format!(
                        "{}×{}  ·  {}  ·  {}  ({}×)",
                        rec.width, rec.height, rec.source, rec.last_solved_date, rec.solve_count
                    )
                }
            } else {
                format!(
                    "{}×{}  ·  {}  ·  {}",
                    rec.width, rec.height, rec.source, rec.last_solved_date
                )
            };
            let meta_pad = if latest_pure { 92 } else { 0 };
            let meta_max_w = (w - 16 - meta_pad).max(40) as f32;
            let meta_fit = self.fit_text_width(FontFace::Regular, 18.0, &meta_line, meta_max_w);
            let meta_clip = PixelRect::new(
                x0 + 8,
                ry,
                x0 + w - if latest_pure { 92 } else { 8 },
                ry + row_h,
            )
            .intersect(clip);
            self.draw_text(
                FontFace::Regular,
                18.0,
                &meta_fit,
                (x0 + 8) as f32,
                (ry + 58) as f32,
                t.muted,
                meta_clip,
            );

            // Right side: Latest solve time + optional PURE badge for that completion
            let right_edge = (x0 + w - 8) as f32;
            self.draw_text_right(
                FontFace::Bold,
                24.0,
                &time_str,
                right_edge,
                (ry + 33) as f32,
                t.ink,
                clip,
            );

            if latest_pure {
                let badge = PixelRect::from_xywh(x0 + w - 84, ry + 42, 76, 24);
                self.fill_rect(badge, t.accent, clip);
                self.draw_text_centered(
                    FontFace::Bold,
                    14.0,
                    "PURE",
                    (badge.x0 + badge.x1) as f32 * 0.5,
                    (badge.y0 + badge.y1) as f32 * 0.5,
                    INK_WHITE,
                    clip,
                );
            }
        }
    }
}
