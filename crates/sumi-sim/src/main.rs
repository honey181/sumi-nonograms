use minifb::{InputCallback, Key, MouseButton, MouseMode, Window, WindowOptions};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use sumi_core::app::{PhysicalButton, SumiApp};
use sumi_core::layout::ScreenSize;
use sumi_core::prefs::{DesignStyle, FrontlightState, PenHardware};
use sumi_core::render::{KeyboardLayer, Renderer};
use sumi_core::stats::{BatteryStatus, LocalDateTime};

struct CharQueue(Rc<RefCell<Vec<char>>>);

impl InputCallback for CharQueue {
    fn add_char(&mut self, uni_char: u32) {
        if let Some(ch) = char::from_u32(uni_char) {
            self.0.borrow_mut().push(ch);
        }
    }
}

fn open_sim_window(
    title: &str,
    screen: ScreenSize,
    typed_chars: &Rc<RefCell<Vec<char>>>,
) -> (Window, usize, usize, Vec<u32>) {
    let win_w = (screen.w / 2) as usize;
    let win_h = (screen.h / 2) as usize;
    let mut window = Window::new(
        title,
        win_w,
        win_h,
        WindowOptions {
            resize: false,
            ..WindowOptions::default()
        },
    )
    .expect("Failed to open simulator window");
    window.set_target_fps(60);
    window.set_input_callback(Box::new(CharQueue(Rc::clone(typed_chars))));
    let rgba_buf = vec![0u32; win_w * win_h];
    (window, win_w, win_h, rgba_buf)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|s| s.as_str()) == Some("--snapshot") {
        let out_dir = PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("."));
        render_visual_snapshots(&out_dir);
        return;
    }

    let data_dir = resolve_data_dir();
    let mut app = SumiApp::new(data_dir);
    let mut renderer = Renderer::new();
    app.set_local_time(LocalDateTime::now());
    app.set_frontlight_state(FrontlightState {
        brightness: 45,
        warmth: 30,
        has_warmth: true,
    });
    app.set_battery_status(Some(BatteryStatus {
        percent: 84,
        charging: false,
    }));

    let typed_chars = Rc::new(RefCell::new(Vec::<char>::new()));
    let (mut window, mut win_w, mut win_h, mut rgba_buf) =
        open_sim_window(&app.desktop_window_title(), app.screen_size, &typed_chars);

    let start_time = Instant::now();
    let mut last_clock_poll_ms: u64 = 0;

    let mut lmb_down = false;
    let mut rmb_down = false;
    let mut panning = false;
    let mut last_pan_pos: Option<(f32, f32)> = None;
    let mut last_title = String::new();

    let mut top_key_down = false;
    let mut bottom_key_down = false;
    let mut last_wheel_zoom_ms: Option<u64> = None;

    if app.render_if_needed(&mut renderer).is_some() {
        blit_eink_2x(&renderer, &mut rgba_buf);
    }

    while window.is_open() {
        let now_ms = start_time.elapsed().as_millis() as u64;
        app.sync_clock_ms(now_ms);
        if now_ms.saturating_sub(last_clock_poll_ms) >= 1000 {
            app.set_local_time(LocalDateTime::now());
            last_clock_poll_ms = now_ms;
        }
        let typing_mode = app.is_accepting_text();

        // Drain physical keyboard characters when in WebPBN Search, Local Search, or Folder Name entry!
        let chars: Vec<char> = typed_chars.borrow_mut().drain(..).collect();
        if typing_mode {
            for ch in chars {
                app.on_text_char(ch);
            }
            if window.is_key_pressed(Key::Backspace, minifb::KeyRepeat::Yes) {
                app.on_text_backspace();
            }
            if window.is_key_pressed(Key::Enter, minifb::KeyRepeat::No)
                || window.is_key_pressed(Key::NumPadEnter, minifb::KeyRepeat::No)
            {
                app.on_text_submit();
            }
            let ctrl = window.is_key_down(Key::LeftCtrl) || window.is_key_down(Key::RightCtrl);
            if ctrl && window.is_key_pressed(Key::V, minifb::KeyRepeat::No) {
                if let Some(clip) = read_windows_clipboard() {
                    app.on_text_paste(&clip);
                }
            }
            if window.is_key_pressed(Key::PageUp, minifb::KeyRepeat::No) {
                app.on_button_down(PhysicalButton::Top, now_ms);
                app.on_button_up(PhysicalButton::Top, now_ms);
            }
            if window.is_key_pressed(Key::PageDown, minifb::KeyRepeat::No) {
                app.on_button_down(PhysicalButton::Bottom, now_ms);
                app.on_button_up(PhysicalButton::Bottom, now_ms);
            }
        } else {
            if window.is_key_pressed(Key::Key1, minifb::KeyRepeat::No) {
                app.set_design_style(DesignStyle::Instrument);
            }
            if window.is_key_pressed(Key::Key2, minifb::KeyRepeat::No) {
                app.set_design_style(DesignStyle::Paperback);
            }
            if window.is_key_pressed(Key::Key3, minifb::KeyRepeat::No) {
                app.set_design_style(DesignStyle::Pocket);
            }
            if window.is_key_pressed(Key::C, minifb::KeyRepeat::No) {
                app.cycle_color_theme();
            }
            // T or F2 toggles Portrait (1264x1680) <-> Landscape (1680x1264) in the desktop simulator!
            if window.is_key_pressed(Key::T, minifb::KeyRepeat::No)
                || window.is_key_pressed(Key::F2, minifb::KeyRepeat::No)
            {
                if lmb_down || rmb_down {
                    app.on_pen_up();
                }
                if top_key_down {
                    app.on_button_up(PhysicalButton::Top, now_ms);
                    top_key_down = false;
                }
                if bottom_key_down {
                    app.on_button_up(PhysicalButton::Bottom, now_ms);
                    bottom_key_down = false;
                }
                last_wheel_zoom_ms = None;
                let next_size = if app.screen_size.is_landscape() {
                    ScreenSize::PORTRAIT
                } else {
                    ScreenSize::LANDSCAPE
                };
                app.on_orientation_changed(next_size, &mut renderer);
                let title = app.desktop_window_title();
                let (w, ww, wh, buf) = open_sim_window(&title, next_size, &typed_chars);
                window = w;
                win_w = ww;
                win_h = wh;
                rgba_buf = buf;
                last_title = title;
                lmb_down = false;
                rmb_down = false;
                panning = false;
                last_pan_pos = None;
                if app.render_if_needed(&mut renderer).is_some() {
                    blit_eink_2x(&renderer, &mut rgba_buf);
                }
                let _ = window.update_with_buffer(&rgba_buf, win_w, win_h);
                continue;
            }

            let top_now = window.is_key_down(Key::Q) || window.is_key_down(Key::Z);
            if top_now && !top_key_down {
                app.on_button_down(PhysicalButton::Top, now_ms);
            } else if !top_now && top_key_down {
                app.on_button_up(PhysicalButton::Top, now_ms);
            }
            top_key_down = top_now;

            let bottom_now = window.is_key_down(Key::W) || window.is_key_down(Key::Y);
            if bottom_now && !bottom_key_down {
                app.on_button_down(PhysicalButton::Bottom, now_ms);
            } else if !bottom_now && bottom_key_down {
                app.on_button_up(PhysicalButton::Bottom, now_ms);
            }
            bottom_key_down = bottom_now;

            if window.is_key_pressed(Key::R, minifb::KeyRepeat::No) {
                app.viewport.reset();
                app.on_zoom_end();
            }
        }

        if window.is_key_pressed(Key::Escape, minifb::KeyRepeat::No) && !app.handle_escape() {
            break;
        }
        if app.exit_requested {
            break;
        }

        app.tick(now_ms);

        let mouse_pos = window
            .get_mouse_pos(MouseMode::Clamp)
            .map(|(x, y)| (x * 2.0, y * 2.0));

        let shift_down = window.is_key_down(Key::LeftShift) || window.is_key_down(Key::RightShift);
        let space_down = !typing_mode && window.is_key_down(Key::Space);
        let lmb_now = window.get_mouse_down(MouseButton::Left);
        let rmb_now = window.get_mouse_down(MouseButton::Right);
        let mmb_now = window.get_mouse_down(MouseButton::Middle);

        if let Some((_, scroll_y)) = window.get_scroll_wheel() {
            if scroll_y.abs() > 0.01 {
                if let Some((sx, sy)) = mouse_pos {
                    let factor = if scroll_y > 0.0 { 1.16 } else { 1.0 / 1.16 };
                    app.on_zoom(factor, sx, sy);
                    last_wheel_zoom_ms = Some(now_ms);
                }
            }
        }

        let want_pan = mmb_now || (space_down && lmb_now);
        if want_pan {
            if lmb_down || rmb_down {
                app.on_pen_up();
            }
            if let Some(pos) = mouse_pos {
                if panning {
                    if let Some(prev) = last_pan_pos {
                        let dx = pos.0 - prev.0;
                        let dy = pos.1 - prev.1;
                        if dx.abs() > 0.1 || dy.abs() > 0.1 {
                            app.on_pan(dx, dy);
                        }
                    }
                }
                panning = true;
                last_pan_pos = Some(pos);
            }
        } else {
            if panning {
                app.on_pan_end();
            }
            panning = false;
            last_pan_pos = None;

            if let Some((sx, sy)) = mouse_pos {
                let any_now = lmb_now || rmb_now;
                let any_prev = lmb_down || rmb_down;

                if any_now && !any_prev {
                    let want_thumb = rmb_now;
                    let want_tail = shift_down && lmb_now;
                    let (raw_barrel, raw_tail) = match app.prefs.pen_hardware {
                        PenHardware::KoboStylus2 => (want_thumb, want_tail),
                        PenHardware::MetapenM2 => (want_tail, want_thumb),
                    };
                    app.on_pen_down(sx, sy, 0.55, raw_barrel, raw_tail, &mut renderer);
                } else if any_now && any_prev {
                    app.on_pen_move(sx, sy, 0.55, &mut renderer);
                } else if !any_now && any_prev {
                    app.on_pen_up();
                } else {
                    app.on_pen_hover(Some((sx, sy)));
                }
            } else if lmb_down || rmb_down {
                app.on_pen_up();
            }
        }

        lmb_down = lmb_now && !want_pan;
        rmb_down = rmb_now && !want_pan;

        if last_wheel_zoom_ms.is_some_and(|t| now_ms.saturating_sub(t) >= 220) {
            last_wheel_zoom_ms = None;
            app.on_zoom_end();
        }

        if app.render_if_needed(&mut renderer).is_some() {
            blit_eink_2x(&renderer, &mut rgba_buf);
        }

        let title = app.desktop_window_title();
        if title != last_title {
            window.set_title(&title);
            last_title = title;
        }

        window
            .update_with_buffer(&rgba_buf, win_w, win_h)
            .expect("Failed to present window buffer");

        std::thread::sleep(Duration::from_millis(2));
    }
}

fn read_windows_clipboard() -> Option<String> {
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", "Get-Clipboard -Raw"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn blit_eink_2x(renderer: &Renderer, dst: &mut [u32]) {
    let src = &renderer.pixels;
    let rw = renderer.width as usize;
    let rh = renderer.height as usize;
    let win_w = rw / 2;
    let win_h = rh / 2;
    let src_stride = rw * 3;
    for dy in 0..win_h {
        let sy0 = dy * 2 * src_stride;
        let sy1 = (dy * 2 + 1) * src_stride;
        let dst_row = dy * win_w;
        for dx in 0..win_w {
            let sx = dx * 2 * 3;
            let r = (src[sy0 + sx] as u32
                + src[sy0 + sx + 3] as u32
                + src[sy1 + sx] as u32
                + src[sy1 + sx + 3] as u32
                + 2)
                >> 2;
            let g = (src[sy0 + sx + 1] as u32
                + src[sy0 + sx + 4] as u32
                + src[sy1 + sx + 1] as u32
                + src[sy1 + sx + 4] as u32
                + 2)
                >> 2;
            let b = (src[sy0 + sx + 2] as u32
                + src[sy0 + sx + 5] as u32
                + src[sy1 + sx + 2] as u32
                + src[sy1 + sx + 5] as u32
                + 2)
                >> 2;
            dst[dst_row + dx] = (r << 16) | (g << 8) | b;
        }
    }
}

fn resolve_data_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = PathBuf::from("data");
            if std::fs::create_dir_all(&candidate).is_ok() {
                return candidate;
            }
            return dir.join("sumi_data");
        }
    }
    PathBuf::from("sumi_data")
}

/// Renders headless full-color P6 PPM snapshots across Portrait (`1264×1680`) and
/// Landscape (`1680×1264`) for every major screen, including Timer/Clock, Statistics,
/// 4-way Rotation settings, Browse Online, Solved Postcard, and Sleep Posters.
fn render_visual_snapshots(out_dir: &std::path::Path) {
    use sumi_core::layout::{PuzzleLayout, Viewport};
    use sumi_core::library::{FolderFilter, STARTER_FOLDER_NAME};
    use sumi_core::online::{BrowseQuery, CatalogEntry, HanjieSort, HanjieTag, OnlineSource};
    use sumi_core::prefs::{ClockMode, ColorTheme, RotationMode, SleepScreen, TimerMode};
    use sumi_core::puzzle::CellState;
    use sumi_core::render::PrefsTab;
    use sumi_core::render_library::ManageModal;
    use sumi_core::stats::{StatsLedger, StatsScope};
    use sumi_core::stroke::{Stroke, StrokePoint};

    std::fs::create_dir_all(out_dir).expect("create snapshot dir");
    let mut app = SumiApp::new(out_dir.join("_tmp_data"));
    let mut renderer = Renderer::new();

    app.meta.mark_solved("webpbn-21011");
    app.meta.mark_solved("hanjiestar-5f101ddff4082d0001aae5c3");
    app.meta.toggle_pin(&app.puzzles[1].id);

    // Mark several starter puzzles truthfully solved so Library cards and Sleep Poster shine!
    for &(idx, secs) in &[(0usize, 84u64), (1, 295), (3, 340), (7, 1142)] {
        for (i, &b) in app.puzzles[idx].solution.iter().enumerate() {
            app.docs[idx].cells[i] = if b { CellState::Filled } else { CellState::Empty };
        }
        app.docs[idx].solved = true;
        app.docs[idx].elapsed_secs = secs;
        app.docs[idx].checks_used = 0;
    }

    // Build Hero Portrait WIP on puzzle #4 (15x15 Shrine Torii): committed rows, red Trial branch,
    // and subtle graphite clue strikethrough marks in the left & top margins.
    let w4 = app.puzzles[4].width;
    let h4 = app.puzzles[4].height;
    let sol4 = app.puzzles[4].solution.clone();
    for r in 0..=7 {
        for c in 0..w4 {
            let idx = r * w4 + c;
            app.docs[4].cells[idx] = if sol4[idx] {
                CellState::Filled
            } else {
                CellState::Crossed
            };
        }
    }
    for c in 0..w4 {
        app.docs[4].cells[14 * w4 + c] = CellState::Filled;
    }
    app.docs[4].start_trial();
    for r in 8..=10 {
        for c in 0..w4 {
            let idx = r * w4 + c;
            if sol4[idx] {
                app.docs[4].cells[idx] = CellState::TrialFilled;
            } else if c <= 2 || c >= 12 {
                app.docs[4].cells[idx] = CellState::TrialCrossed;
            }
        }
    }
    let mut sid = 1u64;
    for r in [0usize, 1, 2, 4, 5, 14] {
        let mut st = Stroke::new(
            sid,
            StrokePoint {
                x: -0.82,
                y: r as f32 + 0.72,
                pressure: 0.55,
            },
            2.4,
            false,
        );
        st.push_with_min_dist(
            StrokePoint {
                x: -0.22,
                y: r as f32 + 0.28,
                pressure: 0.55,
            },
            0.01,
        );
        app.docs[4].strokes.push(st);
        sid += 1;
    }
    for c in [3usize, 4, 10, 11] {
        let mut st = Stroke::new(
            sid,
            StrokePoint {
                x: c as f32 + 0.24,
                y: -0.22,
                pressure: 0.55,
            },
            2.4,
            false,
        );
        st.push_with_min_dist(
            StrokePoint {
                x: c as f32 + 0.76,
                y: -0.78,
                pressure: 0.55,
            },
            0.01,
        );
        app.docs[4].strokes.push(st);
        sid += 1;
    }
    app.docs[4].elapsed_secs = 522; // 08:42

    // Build half-solved Landscape Paperback WIP on puzzle #7 (20x20 Fuji at Dawn).
    let w7 = app.puzzles[7].width;
    let h7 = app.puzzles[7].height;
    let sol7 = app.puzzles[7].solution.clone();
    let mut fuji_wip = sumi_core::history::PuzzleDoc::new(&app.puzzles[7].id, w7, h7);
    for r in 0..=13 {
        for c in 0..w7 {
            let idx = r * w7 + c;
            if sol7[idx] {
                fuji_wip.cells[idx] = CellState::Filled;
            } else if r <= 11 {
                fuji_wip.cells[idx] = CellState::Crossed;
            }
        }
    }
    for c in 0..w7 {
        if !sol7[14 * w7 + c] && !(5..=14).contains(&c) {
            fuji_wip.cells[14 * w7 + c] = CellState::Crossed;
        }
    }
    for r in 0..=5 {
        let mut st = Stroke::new(
            r as u64 + 1,
            StrokePoint {
                x: -0.82,
                y: r as f32 + 0.72,
                pressure: 0.55,
            },
            2.4,
            false,
        );
        st.push_with_min_dist(
            StrokePoint {
                x: -0.22,
                y: r as f32 + 0.28,
                pressure: 0.55,
            },
            0.01,
        );
        fuji_wip.strokes.push(st);
    }
    fuji_wip.elapsed_secs = 875; // 14:35
    let _ = (h4, h7);

    // Put a quick sample note on puzzle #2 as well for the in-progress sleep poster.
    let w2 = app.puzzles[2].width;
    app.docs[2].cells[w2 + 2] = CellState::Filled;
    app.docs[2].cells[w2 + 3] = CellState::Filled;
    app.docs[2].cells[w2 + 4] = CellState::Filled;
    app.docs[2].cells[w2 + 1] = CellState::Crossed;
    app.docs[2].elapsed_secs = 745; // 12m 25s
    app.docs[2].start_trial();
    app.docs[2].cells[2 * w2 + 2] = CellState::TrialFilled;
    app.docs[2].cells[2 * w2 + 3] = CellState::TrialFilled;
    app.docs[2].cells[2 * w2 + 4] = CellState::TrialFilled;
    app.docs[2].cells[2 * w2 + 5] = CellState::TrialCrossed;
    let mut note = Stroke::new(
        1,
        StrokePoint {
            x: 6.15,
            y: 5.5,
            pressure: 0.6,
        },
        2.2,
        false,
    );
    for step in 1..=16 {
        let t = step as f32 / 16.0;
        note.push_with_min_dist(
            StrokePoint {
                x: 6.15 + t * 2.6,
                y: 5.5 + (t * std::f32::consts::TAU).sin() * 0.28,
                pressure: 0.6,
            },
            0.01,
        );
    }
    app.docs[2].strokes.push(note);

    // Build a realistic populated Statistics ledger for visual QA of the Statistics screen!
    let today = LocalDateTime::from_ymd_hms(2026, 12, 20, 14, 32, 0);
    let mut ledger = StatsLedger::default();
    let sample_solves = [
        ("builtin-01", "Teacup", "Sumi", 5, 5, 74, 0, 1, 0, (2026, 10, 4)),
        ("builtin-02", "Paper Crane", "Sumi", 10, 10, 295, 0, 2, 0, (2026, 10, 18)),
        ("builtin-03", "Mountain Torii", "Sumi", 10, 10, 384, 1, 4, 1, (2026, 11, 2)),
        ("webpbn-21011", "Autumn Fox", "miki", 15, 15, 812, 0, 3, 1, (2026, 11, 14)),
        ("webpbn-19204", "Lantern Gate", "kuro", 15, 15, 690, 0, 2, 0, (2026, 11, 27)),
        ("hs-401", "Cerro Arco", "serban", 25, 20, 1980, 0, 9, 2, (2026, 12, 6)),
        ("hs-402", "Kyoto Tram", "yuna", 20, 20, 1450, 1, 7, 1, (2026, 12, 13)),
        ("builtin-04", "Pine Bonsai", "Sumi", 15, 15, 628, 0, 1, 0, (2026, 12, 16)),
        ("hs-403", "Night Owl", "haru", 10, 10, 241, 0, 0, 0, (2026, 12, 17)),
        ("webpbn-33812", "Cat on Roof", "elena", 15, 15, 588, 0, 2, 1, (2026, 12, 18)),
        ("builtin-05", "Lighthouse", "Sumi", 20, 20, 1320, 0, 5, 1, (2026, 12, 19)),
        ("builtin-06", "Steaming Ramen", "Sumi", 15, 15, 522, 0, 1, 0, (2026, 12, 20)),
    ];
    for (idx_s, (id, title, author, w, h, secs, checks, undos, trials, (y, m, d))) in
        sample_solves.into_iter().enumerate()
    {
        let dt = LocalDateTime::from_ymd_hms(y, m, d, 19, 15, 0);
        let p = sumi_core::puzzle::Puzzle {
            id: id.into(),
            number: idx_s as u32 + 1,
            title: title.into(),
            author: author.into(),
            difficulty: 3,
            quality_rating: None,
            diff_rating: None,
            added_at: 0,
            disk_folder: None,
            built_in: true,
            source_url: None,
            width: w,
            height: h,
            row_clues: vec![vec![0]; h],
            col_clues: vec![vec![0]; w],
            solution: vec![false; w * h],
        };
        let mut d_doc = sumi_core::history::PuzzleDoc::new(id, w, h);
        d_doc.elapsed_secs = secs;
        d_doc.checks_used = checks;
        d_doc.undos_used = undos;
        d_doc.trial_commits = trials;
        for cell in d_doc.cells.iter_mut().take(w * h / 2) {
            *cell = CellState::Filled;
        }
        let dk = dt.date_key();
        ledger.add_active_seconds(&dk, secs);
        ledger.record_solve(&p, &d_doc, 1_790_000_000 + idx_s as u64 * 86_400, &dk);
    }

    renderer.set_theme(ColorTheme::SignalVermilion);
    app.prefs.color_theme = ColorTheme::SignalVermilion;
    app.prefs.clock_mode = ClockMode::H24;
    app.prefs.timer_mode = TimerMode::LiveSeconds;
    app.prefs.show_timer = true;
    app.prefs.show_battery = true;
    app.prefs.rotation_mode = RotationMode::AutoAll4;
    app.prefs.sleep_screen = SleepScreen::PuzzlePoster;
    app.prefs.auto_fill_line_back = true;
    app.prefs.auto_fill_shaded = true;
    app.prefs.set_nib_boldness_mm(0.25);
    app.prefs.set_fill_percent(65);

    // Organize realistic Home folders: "Starter Folio" (auto-created!), "Favorites" folder, + 1 unfiled root puzzle!
    let _ = app.meta.create_folder("Evening Chill", &out_dir.join("_tmp_data"));
    app.meta.toggle_folder_pin(STARTER_FOLDER_NAME);
    app.meta.assign_folder(&app.puzzles[6].id, Some("Evening Chill"));
    app.meta.assign_folder(&app.puzzles[7].id, None); // unfiled root puzzle sitting next to folders!

    let bat_sample = Some(BatteryStatus {
        percent: 84,
        charging: false,
    });
    let lq_root = sumi_core::library::LocalQuery::default();
    let lq_folder = sumi_core::library::LocalQuery {
        folder: FolderFilter::Named(STARTER_FOLDER_NAME.into()),
        ..Default::default()
    };
    let empty_sel = std::collections::HashSet::new();
    let empty_fsel = std::collections::HashSet::new();

    // ================= PORTRAIT SNAPSHOTS (1264 x 1680) =================
    renderer.resize(ScreenSize::PORTRAIT);

    // 1a. Portrait Library Root (Folder cards + unfiled puzzle + battery indicator)
    renderer.render_index_page(
        &app.puzzles,
        &app.docs,
        &app.meta,
        &app.prefs,
        &lq_root,
        0,
        false,
        false,
        KeyboardLayer::Lower,
        false,
        &empty_sel,
        &empty_fsel,
        bat_sample,
        None,
    );
    write_ppm(&out_dir.join("p_index_folders_root.ppm"), &renderer);

    // 1b. Portrait Inside "Starter Folio" Folder (< Library | Starter Folio breadcrumb + puzzles!)
    renderer.render_index_page(
        &app.puzzles,
        &app.docs,
        &app.meta,
        &app.prefs,
        &lq_folder,
        0,
        false,
        false,
        KeyboardLayer::Lower,
        false,
        &empty_sel,
        &empty_fsel,
        bat_sample,
        None,
    );
    write_ppm(&out_dir.join("p_index_vermilion.ppm"), &renderer);

    // 1c. Portrait Folder Actions Modal (Manage folder directly from Home!)
    let mut f_sel = std::collections::HashSet::new();
    f_sel.insert(STARTER_FOLDER_NAME.to_string());
    renderer.render_index_page(
        &app.puzzles,
        &app.docs,
        &app.meta,
        &app.prefs,
        &lq_root,
        0,
        false,
        false,
        KeyboardLayer::Lower,
        true,
        &empty_sel,
        &f_sel,
        bat_sample,
        Some(&ManageModal::FolderActions {
            name: STARTER_FOLDER_NAME.into(),
            count: 6,
            confirm_delete_all: false,
        }),
    );
    write_ppm(&out_dir.join("p_folder_manage_modal.ppm"), &renderer);

    // 2. Portrait Puzzle (Instrument style, 15x15 Shrine Torii with Trial branch & clue strikethroughs)
    let lay_p = PuzzleLayout::compute_for(&app.puzzles[4], DesignStyle::Instrument, ScreenSize::PORTRAIT);
    renderer.render_puzzle_page(
        &app.puzzles[4],
        &app.docs[4],
        &app.meta,
        &lay_p,
        Viewport::default(),
        &app.prefs,
        None,
        Some(lay_p.cell_center(11, 7)),
        false,
        false,
        false,
        None,
        Some("08:42  ·  14:32"),
        bat_sample,
        None,
        false,
        false,
        false,
    );
    write_ppm(&out_dir.join("p_puzzle_timer_vermilion.ppm"), &renderer);

    // 3. Portrait Statistics screen
    renderer.render_stats_page(&ledger, StatsScope::AllTime, &today, &app.puzzles, 0, false, None);
    write_ppm(&out_dir.join("p_stats_vermilion.ppm"), &renderer);

    // 4. Portrait Settings -> Grid & Buttons (including SleepCover & Left-Edge Light Swipe toggles)
    renderer.render_preferences_page(&app.prefs, &app.meta, ledger.records.len(), PrefsTab::Grid, false, None, None, None);
    write_ppm(&out_dir.join("p_settings_grid.ppm"), &renderer);

    renderer.render_preferences_page(
        &app.prefs,
        &app.meta,
        ledger.records.len(),
        PrefsTab::Buttons,
        false,
        None,
        None,
        Some("Hardware: KX122 2-001e OK (unlatched 1×)  ·  3 tilt events  ·  Current: Portrait UR"),
    );
    write_ppm(&out_dir.join("p_settings_buttons.ppm"), &renderer);

    // 4b. Portrait Frontlight & Warmth modal over Library (with low-battery 9% alert badge visible!)
    renderer.render_index_page(
        &app.puzzles,
        &app.docs,
        &app.meta,
        &app.prefs,
        &lq_root,
        0,
        false,
        false,
        KeyboardLayer::Lower,
        false,
        &empty_sel,
        &empty_fsel,
        Some(BatteryStatus {
            percent: 9,
            charging: false,
        }),
        None,
    );
    renderer.render_frontlight_modal(FrontlightState {
        brightness: 45,
        warmth: 30,
        has_warmth: true,
    });
    write_ppm(&out_dir.join("p_frontlight_modal.ppm"), &renderer);

    // 5. Portrait Puzzle Solved celebration card (with Solve Time, PURE, NEW BEST!)
    let lay0_p = PuzzleLayout::compute_for(&app.puzzles[0], app.prefs.design_style, ScreenSize::PORTRAIT);
    renderer.render_puzzle_page(
        &app.puzzles[0],
        &app.docs[0],
        &app.meta,
        &lay0_p,
        Viewport::default(),
        &app.prefs,
        None,
        None,
        false,
        false,
        false,
        None,
        Some("08:42  ·  14:32"),
        bat_sample,
        None,
        false,
        false,
        false,
    );
    let mut modal_hits = Vec::new();
    renderer.render_manage_modal(
        &app.puzzles,
        &app.docs,
        &app.meta,
        &ManageModal::PuzzleSolved {
            idx: 0,
            new_best: true,
        },
        &mut modal_hits,
        renderer.full_rect(),
    );
    write_ppm(&out_dir.join("p_puzzle_solved_card.ppm"), &renderer);

    // ================= LANDSCAPE SNAPSHOTS (1680 x 1264) =================
    renderer.resize(ScreenSize::LANDSCAPE);

    // 6a. Landscape Library Root (Folder Cards + Unfiled puzzle + Battery badge!)
    renderer.render_index_page(
        &app.puzzles,
        &app.docs,
        &app.meta,
        &app.prefs,
        &lq_root,
        0,
        false,
        false,
        KeyboardLayer::Lower,
        false,
        &empty_sel,
        &empty_fsel,
        bat_sample,
        None,
    );
    write_ppm(&out_dir.join("l_index_folders_root.ppm"), &renderer);

    // 6b. Landscape Inside "Starter Folio" (< Library | Starter Folio + 4x2 grid!)
    renderer.render_index_page(
        &app.puzzles,
        &app.docs,
        &app.meta,
        &app.prefs,
        &lq_folder,
        0,
        false,
        false,
        KeyboardLayer::Lower,
        false,
        &empty_sel,
        &empty_fsel,
        bat_sample,
        None,
    );
    write_ppm(&out_dir.join("l_index_vermilion.ppm"), &renderer);

    // 7. Landscape Puzzle (Instrument slim 68px chrome + live timer + clock + battery!)
    let lay_l = PuzzleLayout::compute_for(&app.puzzles[2], DesignStyle::Instrument, ScreenSize::LANDSCAPE);
    renderer.render_puzzle_page(
        &app.puzzles[2],
        &app.docs[2],
        &app.meta,
        &lay_l,
        Viewport::default(),
        &app.prefs,
        None,
        Some(lay_l.cell_center(4, 4)),
        false,
        false,
        false,
        None,
        Some("12:25  ·  14:32"),
        bat_sample,
        None,
        false,
        false,
        false,
    );
    write_ppm(&out_dir.join("l_puzzle_timer_vermilion.ppm"), &renderer);

    // 8. Landscape Puzzle (Paperback style, 20x20 Fuji at Dawn half-solved + live timer + battery!)
    let mut pb_prefs = app.prefs.clone();
    pb_prefs.design_style = DesignStyle::Paperback;
    let lay_pb = PuzzleLayout::compute_for(&app.puzzles[7], DesignStyle::Paperback, ScreenSize::LANDSCAPE);
    renderer.render_puzzle_page(
        &app.puzzles[7],
        &fuji_wip,
        &app.meta,
        &lay_pb,
        Viewport::default(),
        &pb_prefs,
        None,
        None,
        false,
        false,
        false,
        None,
        Some("14:35  ·  14:32"),
        bat_sample,
        None,
        false,
        false,
        false,
    );
    write_ppm(&out_dir.join("l_puzzle_paperback.ppm"), &renderer);

    // 9. Landscape Statistics (2-column split!)
    renderer.render_stats_page(&ledger, StatsScope::AllTime, &today, &app.puzzles, 0, false, None);
    write_ppm(&out_dir.join("l_stats_vermilion.ppm"), &renderer);

    // 10. Landscape Settings -> Buttons (2-column + full-width 4-Way Screen Rotation + SleepCover + Edge Light!)
    renderer.render_preferences_page(
        &app.prefs,
        &app.meta,
        ledger.records.len(),
        PrefsTab::Buttons,
        false,
        None,
        None,
        Some("Hardware: KX122 2-001e OK (unlatched 1×)  ·  3 tilt events  ·  Current: Landscape CW"),
    );
    write_ppm(&out_dir.join("l_settings_buttons.ppm"), &renderer);

    // 10a. Landscape Settings Reset & Factory Reset modal
    renderer.render_preferences_page(
        &app.prefs,
        &app.meta,
        ledger.records.len(),
        PrefsTab::Buttons,
        false,
        Some(sumi_core::render::SettingsResetModal::default()),
        None,
        None,
    );
    write_ppm(&out_dir.join("l_settings_reset_modal.ppm"), &renderer);

    // 10b. Landscape Settings -> Grid (Auto-Sleep + Battery-Smart Live Timer balanced 2-column!)
    renderer.render_preferences_page(&app.prefs, &app.meta, ledger.records.len(), PrefsTab::Grid, false, None, None, None);
    write_ppm(&out_dir.join("l_settings_grid.ppm"), &renderer);

    // 11. Landscape Settings -> Pen (2-column sliders!)
    renderer.render_preferences_page(&app.prefs, &app.meta, ledger.records.len(), PrefsTab::Pen, false, None, None, None);
    write_ppm(&out_dir.join("l_settings_pen.ppm"), &renderer);

    // 12. Landscape Settings -> Style (3 horizontal cards + 5 color swatches!)
    renderer.render_preferences_page(&app.prefs, &app.meta, ledger.records.len(), PrefsTab::Style, false, None, None, None);
    write_ppm(&out_dir.join("l_settings_style.ppm"), &renderer);

    // 13. Landscape Browse Online (2-column catalog in Blueprint Indigo!)
    renderer.set_theme(ColorTheme::BlueprintIndigo);
    app.prefs.color_theme = ColorTheme::BlueprintIndigo;
    let hs_entries = vec![
        CatalogEntry {
            source: OnlineSource::HanjieStar,
            canonical_id: "hanjiestar-5f101ddff4082d0001aae5c3".into(),
            display_id: "HS".into(),
            fetch_target: "https://www.hanjie-star.com/en-us/picross-puzzles/taureau/5f101ddff4082d0001aae5c3".into(),
            title: "Taureau".into(),
            author: "coste.charlotte12".into(),
            width: 15,
            height: 15,
            quality: None,
            difficulty: Some(3.75),
            extra_meta: "432 hearts  |  501 solved  |  33% pass".into(),
        },
        CatalogEntry {
            source: OnlineSource::HanjieStar,
            canonical_id: "hanjiestar-6ab3b168dde5e30001d34f91".into(),
            display_id: "HS".into(),
            fetch_target: "https://www.hanjie-star.com/en-us/picross-puzzles/postcard-cerro-arco/6ab3b168dde5e30001d34f91".into(),
            title: "Cerro Arco".into(),
            author: "serban".into(),
            width: 40,
            height: 25,
            quality: None,
            difficulty: Some(4.5),
            extra_meta: "99 hearts  |  54 solved  |  21% pass".into(),
        },
        CatalogEntry {
            source: OnlineSource::HanjieStar,
            canonical_id: "hanjiestar-7bc123".into(),
            display_id: "HS".into(),
            fetch_target: "https://www.hanjie-star.com/en-us/picross-puzzles/fox/7bc123".into(),
            title: "Autumn Fox".into(),
            author: "miki".into(),
            width: 20,
            height: 15,
            quality: None,
            difficulty: Some(3.1),
            extra_meta: "215 hearts  |  890 solved  |  61% pass".into(),
        },
        CatalogEntry {
            source: OnlineSource::HanjieStar,
            canonical_id: "hanjiestar-8cd456".into(),
            display_id: "HS".into(),
            fetch_target: "https://www.hanjie-star.com/en-us/picross-puzzles/lantern/8cd456".into(),
            title: "Stone Lantern".into(),
            author: "kuro".into(),
            width: 15,
            height: 20,
            quality: None,
            difficulty: Some(4.0),
            extra_meta: "184 hearts  |  412 solved  |  48% pass".into(),
        },
    ];
    let bq_hs = BrowseQuery {
        source: OnlineSource::HanjieStar,
        hanjie_tag: HanjieTag::Animal,
        hanjie_sort: HanjieSort::TopRated,
        ..Default::default()
    };
    renderer.render_online_page(
        &bq_hs,
        &hs_entries,
        &app.puzzles,
        &app.meta,
        Some(6828),
        true,
        true,
        false,
        KeyboardLayer::Lower,
        false,
        None,
    );
    write_ppm(&out_dir.join("l_online_blueprint.ppm"), &renderer);

    // 13b. Portrait Online Browser with URL Symbols Keyboard open
    renderer.resize(ScreenSize::PORTRAIT);
    let bq_url = BrowseQuery {
        source: OnlineSource::WebPbn,
        search_text: "https://webpbn.com/play.cgi?id=21011".into(),
        ..Default::default()
    };
    renderer.render_online_page(
        &bq_url,
        &hs_entries,
        &app.puzzles,
        &app.meta,
        Some(12),
        true,
        false,
        true,
        KeyboardLayer::Symbols,
        false,
        None,
    );
    write_ppm(&out_dir.join("p_online_kb_symbols.ppm"), &renderer);
    renderer.resize(ScreenSize::LANDSCAPE);

    // 14. Landscape Puzzle Solved 2-Pane Horizontal Gallery Postcard!
    renderer.set_theme(ColorTheme::SignalVermilion);
    app.prefs.color_theme = ColorTheme::SignalVermilion;
    let lay0_l = PuzzleLayout::compute_for(&app.puzzles[0], app.prefs.design_style, ScreenSize::LANDSCAPE);
    renderer.render_puzzle_page(
        &app.puzzles[0],
        &app.docs[0],
        &app.meta,
        &lay0_l,
        Viewport::default(),
        &app.prefs,
        None,
        None,
        false,
        false,
        false,
        None,
        Some("08:42  ·  14:32"),
        bat_sample,
        None,
        false,
        false,
        false,
    );
    modal_hits.clear();
    renderer.render_manage_modal(
        &app.puzzles,
        &app.docs,
        &app.meta,
        &ManageModal::PuzzleSolved {
            idx: 0,
            new_best: true,
        },
        &mut modal_hits,
        renderer.full_rect(),
    );
    write_ppm(&out_dir.join("l_puzzle_solved_postcard.ppm"), &renderer);

    // 15. Landscape Horizontal Sleep Poster (in-progress barcode)
    renderer.render_sleep_overlay(&app.puzzles, &app.docs, Some(2), &app.prefs);
    write_ppm(&out_dir.join("l_sleep_poster_progress.ppm"), &renderer);

    // 16. Landscape Horizontal Sleep Poster (solved 20x20 Fuji at Dawn artwork)
    renderer.render_sleep_overlay(&app.puzzles, &app.docs, Some(7), &app.prefs);
    write_ppm(&out_dir.join("l_sleep_poster_solved.ppm"), &renderer);
}

fn write_ppm(path: &std::path::Path, renderer: &Renderer) {
    let mut out = format!("P6\n{} {}\n255\n", renderer.width, renderer.height).into_bytes();
    out.extend_from_slice(&renderer.pixels);
    std::fs::write(path, out).expect("write ppm");
}
