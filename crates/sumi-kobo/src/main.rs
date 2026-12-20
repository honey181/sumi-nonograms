//! Kobo Libra Colour (`Monza`, MediaTek MT8113T / Kaleido 3) native runtime.
//!
//! Wires `sumi-core::app::SumiApp` directly to:
//! - NiLuJe's static `libfbink.a` for Kaleido 3 RGB24 rendering (`WFM_DU`/`WFM_A2` live pencil trails
//!   and live timer ticks, `WFM_GC16` crisp non-flashing partial snaps, `WFM_GCC16` full page turns).
//! - Native Linux `evdev` (fixed 16-byte ARM32 `input_event` reader) for Metapen M2 / Kobo Stylus 2
//!   MPP digitizer, capacitive multi-touch with 350 ms palm rejection, physical page-turn buttons,
//!   Power button, SleepCover hall sensor, and full 4-way auto-rotation (`UR`/`CW`/`UD`/`CCW`).
//! - Thermal/battery-friendly zero-CPU blocking `poll()` loop, hardware battery telemetry,
//!   on-demand Wi-Fi only inside Browse Online, and safe MTK suspend/standby Sleep Screen lifecycle.

mod fbink;
mod input;
mod kx122;
mod power;

use fbink::{
    get_local_time, install_signal_handlers, sync_filesystem, termination_signal_received,
    KoboDisplay,
};
use input::{KoboEvent, KoboInput, SleepReason};
use kx122::Kx122Guard;
use power::KoboPower;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use sumi_core::app::{Screen, SumiApp};
use sumi_core::layout::Orientation;
use sumi_core::prefs::{ColorTheme, RotationMode};
use sumi_core::render::{PrefsTab, RefreshKind, Renderer};

const ROTATION_DEBOUNCE_MS: u64 = 350;
const COVER_SLEEP_DEBOUNCE_MS: u64 = 350;
const BATTERY_POLL_INTERVAL_MS: u64 = 60_000;
const POWER_LOG_INTERVAL_MS: u64 = 300_000;
const KX122_WAKE_RECHECK_MS: u64 = 1_500;
const EDGE_LIGHT_ZONE_PX: f32 = 64.0;
const EDGE_LIGHT_MARGIN_Y_PX: f32 = 96.0;
const EDGE_LIGHT_STEP_PX: f32 = 36.0;
const EDGE_LIGHT_STEP_PCT: i32 = 5;

fn main() {
    install_signal_handlers();

    let data_dir = std::env::var_os("SUMI_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/mnt/onboard/.adds/sumi/data"));

    let mut display = match KoboDisplay::open() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("sumi-kobo: {}", e);
            std::process::exit(1);
        }
    };

    let mut input = KoboInput::open();
    let mut power_ctl = KoboPower::init();
    let mut kx122 = Kx122Guard::discover();
    // Release any KX122 interrupt latch carried over from Nickel before Sumi launched!
    kx122.check_and_unlatch("startup");
    input.log_devices();

    let mut app = SumiApp::new(data_dir);
    let mut renderer = Renderer::new();

    // Remember startup orientation so exiting back to Nickel restores the exact rotation Nickel expects.
    let startup_ori = display.orientation();
    // Honor the saved RotationMode at startup (keeping Portrait or Landscape when allowed).
    let mut cur_ori = startup_ori;
    if !app.prefs.rotation_mode.allows(cur_ori) {
        let target = match app.prefs.rotation_mode {
            RotationMode::PortraitOnly => Orientation::Ur,
            RotationMode::LandscapeOnly => Orientation::Cw,
            RotationMode::AutoAll4 | RotationMode::Locked => cur_ori,
        };
        if display.set_orientation(target) {
            cur_ori = display.orientation();
        }
    }
    app.set_screen_size(cur_ori.screen_size(), &mut renderer);
    app.set_local_time(get_local_time());
    app.set_battery_status(power_ctl.read_battery());
    app.set_frontlight_state(power_ctl.current_frontlight());
    app.set_rotation_note(Some(
        kx122.status_note(cur_ori, input.gyro_event_count()),
    ));

    eprintln!(
        "sumi-kobo ready: {}x{} ori={:?} color={} mtk={} rota={} (UR={} CW={} UD={} CCW={}) swap={} mx={} my={} devs={}",
        display.info.view_width,
        display.info.view_height,
        cur_ori,
        display.info.has_color_panel,
        display.info.is_mtk,
        display.info.current_rota,
        display.info.rota_ur,
        display.info.rota_cw,
        display.info.rota_ud,
        display.info.rota_ccw,
        display.info.touch_swap_axes,
        display.info.touch_mirror_x,
        display.info.touch_mirror_y,
        input.device_count(),
    );

    // Paint initial frame cleanly
    display.wakeup_epdc();
    if let Some(req) = app.render_if_needed(&mut renderer) {
        let is_mono = app.prefs.color_theme == ColorTheme::PureInk;
        display.blit_renderer(&renderer, req, is_mono);
    }

    let start = Instant::now();
    app.reset_idle_at(0);
    let mut events: Vec<KoboEvent> = Vec::with_capacity(64);
    let mut finger_on_canvas = false;
    let mut finger_panned_canvas = false;
    let mut finger_ui_active = false;
    let mut finger_ui_pos = (0.0f32, 0.0f32);
    let mut edge_light_active = false;
    let mut edge_light_moved = false;
    let mut edge_light_start = (0.0f32, 0.0f32);
    let mut edge_light_accum_y = 0.0f32;
    let mut last_epdc_wake_ms: u64 = 0;
    let mut last_battery_poll_ms: u64 = 0;
    let mut last_power_log_ms: u64 = 0;
    let mut pending_fast: Option<sumi_core::render::RefreshRequest> = None;
    let mut last_fast_blit_ms: u64 = 0;
    let mut pending_rotation: Option<(Orientation, u64)> = None;
    let mut pending_cover_sleep: Option<(SleepReason, u64)> = None;
    let mut kx122_recheck_at_ms: Option<u64> = None;
    let mut was_online_screen = false;
    let mut was_buttons_prefs = false;
    let mut poll_wakeups: u64 = 0;
    let mut fast_blits: u64 = 0;
    let mut clean_blits: u64 = 0;
    let mut full_blits: u64 = 0;

    while !app.exit_requested && !termination_signal_received() {
        let now_ms = start.elapsed().as_millis() as u64;
        let mut timeout_ms = if pending_fast.is_some() {
            16
        } else if power_ctl.is_wifi_connecting() {
            150
        } else {
            app.next_poll_timeout_ms(now_ms)
        };
        if let Some((_, deadline)) = pending_rotation {
            let rem = deadline.saturating_sub(now_ms).clamp(16, 400) as i32;
            timeout_ms = if timeout_ms < 0 {
                rem
            } else {
                timeout_ms.min(rem)
            };
        }
        if let Some((_, deadline)) = pending_cover_sleep {
            let rem = deadline.saturating_sub(now_ms).clamp(16, 400) as i32;
            timeout_ms = if timeout_ms < 0 {
                rem
            } else {
                timeout_ms.min(rem)
            };
        }
        if let Some(deadline) = kx122_recheck_at_ms {
            let rem = deadline.saturating_sub(now_ms).clamp(50, 2000) as i32;
            timeout_ms = if timeout_ms < 0 {
                rem
            } else {
                timeout_ms.min(rem)
            };
        }

        events.clear();
        input.poll_events(timeout_ms, &start, &display.info, &mut events);
        poll_wakeups = poll_wakeups.saturating_add(1);

        let now_ms = start.elapsed().as_millis() as u64;
        // CRITICAL: Sync monotonic clock BEFORE dispatching any input events so long-press
        // card holds and activity timestamps NEVER read a stale pre-poll timestamp!
        app.sync_clock_ms(now_ms);
        app.set_local_time(get_local_time());

        // One-shot post-wake KX122 follow-up check (catches delayed kernel skip-first-interrupt)
        if let Some(deadline) = kx122_recheck_at_ms {
            if now_ms >= deadline {
                kx122_recheck_at_ms = None;
                if kx122.check_and_unlatch("wake-followup") {
                    app.set_rotation_note(Some(
                        kx122.status_note(display.orientation(), input.gyro_event_count()),
                    ));
                }
            }
        }

        // Piggyback battery reads at most once per minute (zero extra wakeups!)
        if now_ms.saturating_sub(last_battery_poll_ms) >= BATTERY_POLL_INTERVAL_MS {
            last_battery_poll_ms = now_ms;
            let bat = power_ctl.read_battery();
            app.set_battery_status(bat);
            if now_ms.saturating_sub(last_power_log_ms) >= POWER_LOG_INTERVAL_MS {
                last_power_log_ms = now_ms;
                eprintln!(
                    "sumi-kobo telemetry: up={}s bat={:?} wakeups={} blits=(fast={} clean={} full={}) gyro_ev={}",
                    now_ms / 1000,
                    bat,
                    poll_wakeups,
                    fast_blits,
                    clean_blits,
                    full_blits,
                    input.gyro_event_count(),
                );
            }
        }

        // Poll async Wi-Fi bring-up while on Browse Online
        if let Some(connected) = power_ctl.poll_wifi_ready() {
            if matches!(app.screen, Screen::Online) {
                if connected {
                    app.trigger_catalog_search();
                } else {
                    app.set_online_status_message("Wi-Fi unavailable — connect in Kobo Settings first");
                }
            }
        }

        // Debounced EPDC wakeup after user activity (matches Nickel's ~2s debounce on MTK)
        if !events.is_empty() && now_ms.saturating_sub(last_epdc_wake_ms) >= 2000 {
            display.wakeup_epdc();
            last_epdc_wake_ms = now_ms;
        }

        let mut sleep_trigger: Option<String> = None;

        for ev in events.drain(..) {
            match ev {
                KoboEvent::PenDown {
                    x,
                    y,
                    pressure,
                    raw_barrel,
                    raw_tail,
                } => {
                    if pending_cover_sleep.take().is_some() {
                        eprintln!("sumi-kobo sleep: cancelled brief cover/magnet pulse on PenDown");
                    }
                    if finger_panned_canvas {
                        app.on_pan_end();
                    }
                    if finger_ui_active {
                        app.on_pen_up();
                    }
                    edge_light_active = false;
                    edge_light_moved = false;
                    edge_light_accum_y = 0.0;
                    finger_on_canvas = false;
                    finger_panned_canvas = false;
                    finger_ui_active = false;
                    app.note_wake_activity(now_ms);
                    app.on_pen_down(x, y, pressure, raw_barrel, raw_tail, &mut renderer);
                }
                KoboEvent::PenMove { x, y, pressure } => {
                    app.note_wake_activity(now_ms);
                    app.on_pen_move(x, y, pressure, &mut renderer);
                }
                KoboEvent::PenUp => {
                    app.note_wake_activity(now_ms);
                    app.on_pen_up();
                }
                KoboEvent::PenHover(pos) => {
                    if pos.is_some() {
                        if pending_cover_sleep.take().is_some() {
                            eprintln!("sumi-kobo sleep: cancelled brief cover/magnet pulse on PenHover");
                        }
                        app.note_wake_activity(now_ms);
                    }
                    app.on_pen_hover(pos);
                }
                KoboEvent::FingerDown { x, y } => {
                    if pending_cover_sleep.take().is_some() {
                        eprintln!("sumi-kobo sleep: cancelled brief cover/magnet pulse on FingerDown");
                    }
                    app.note_wake_activity(now_ms);
                    finger_panned_canvas = false;
                    edge_light_active = false;
                    edge_light_moved = false;
                    edge_light_accum_y = 0.0;
                    let in_edge_light_zone = app.prefs.edge_frontlight_swipe
                        && !app.is_modal_or_menu_open()
                        && x <= EDGE_LIGHT_ZONE_PX
                        && y >= EDGE_LIGHT_MARGIN_Y_PX
                        && y <= (app.screen_size.h as f32 - EDGE_LIGHT_MARGIN_Y_PX);
                    if in_edge_light_zone {
                        edge_light_active = true;
                        edge_light_start = (x, y);
                        finger_on_canvas = false;
                        finger_ui_active = false;
                    } else if app.is_puzzle_canvas_point(x, y) {
                        // Never mark cells with a bare finger; allow 1-finger panning only when zoomed.
                        finger_on_canvas = true;
                        finger_ui_active = false;
                    } else {
                        finger_on_canvas = false;
                        finger_ui_active = true;
                        finger_ui_pos = (x, y);
                        app.on_pen_down(x, y, 0.7, false, false, &mut renderer);
                    }
                }
                KoboEvent::FingerMove { dx, dy } => {
                    app.note_wake_activity(now_ms);
                    if edge_light_active {
                        // Swipe up brightens; swipe down dims.
                        edge_light_accum_y -= dy;
                        let steps = (edge_light_accum_y / EDGE_LIGHT_STEP_PX).trunc() as i32;
                        if steps != 0 {
                            edge_light_moved = true;
                            edge_light_accum_y -= steps as f32 * EDGE_LIGHT_STEP_PX;
                            if app.adjust_frontlight_brightness(steps * EDGE_LIGHT_STEP_PCT) {
                                if let Some(fl) = app.take_frontlight_update() {
                                    power_ctl.set_frontlight(fl.brightness, fl.warmth);
                                }
                            }
                        }
                    } else if finger_on_canvas && app.viewport.is_zoomed() {
                        app.on_pan(dx, dy);
                        finger_panned_canvas = true;
                    } else if finger_ui_active {
                        finger_ui_pos.0 += dx;
                        finger_ui_pos.1 += dy;
                        app.on_pen_move(finger_ui_pos.0, finger_ui_pos.1, 0.7, &mut renderer);
                    }
                }
                KoboEvent::FingerUp => {
                    app.note_wake_activity(now_ms);
                    let was_panned = finger_panned_canvas;
                    let was_edge_tap = edge_light_active && !edge_light_moved;
                    let (ex, ey) = edge_light_start;
                    edge_light_active = false;
                    edge_light_moved = false;
                    edge_light_accum_y = 0.0;
                    finger_on_canvas = false;
                    finger_panned_canvas = false;
                    if was_edge_tap && !app.is_puzzle_canvas_point(ex, ey) {
                        app.on_pen_down(ex, ey, 0.7, false, false, &mut renderer);
                        app.on_pen_up();
                    }
                    if was_panned {
                        app.on_pan_end();
                    }
                    if finger_ui_active {
                        finger_ui_active = false;
                        app.on_pen_up();
                    }
                }
                KoboEvent::PinchZoom {
                    factor,
                    anchor_x,
                    anchor_y,
                    pan_dx,
                    pan_dy,
                } => {
                    app.note_wake_activity(now_ms);
                    if finger_ui_active {
                        finger_ui_active = false;
                        app.on_pen_up();
                    }
                    edge_light_active = false;
                    edge_light_moved = false;
                    edge_light_accum_y = 0.0;
                    finger_on_canvas = false;
                    finger_panned_canvas = false;
                    if (factor - 1.0).abs() >= 0.02 {
                        app.on_zoom(factor, anchor_x, anchor_y);
                    }
                    if pan_dx.hypot(pan_dy) >= 8.0 {
                        app.on_pan(pan_dx, pan_dy);
                    }
                }
                KoboEvent::PinchEnd => {
                    app.note_wake_activity(now_ms);
                    app.on_zoom_end();
                }
                KoboEvent::ButtonDown(btn) => {
                    if pending_cover_sleep.take().is_some() {
                        eprintln!("sumi-kobo sleep: cancelled brief cover/magnet pulse on ButtonDown");
                    }
                    app.note_wake_activity(now_ms);
                    app.on_button_down(btn, now_ms);
                }
                KoboEvent::ButtonUp(btn) => {
                    app.note_wake_activity(now_ms);
                    app.on_button_up(btn, now_ms);
                }
                KoboEvent::Rotate(ori) => {
                    app.note_wake_activity(now_ms);
                    app.set_rotation_note(Some(
                        kx122.status_note(display.orientation(), input.gyro_event_count()),
                    ));
                    if ori == display.orientation() {
                        pending_rotation = None;
                    } else if app.prefs.rotation_mode.allows(ori) {
                        pending_rotation = Some((ori, now_ms + ROTATION_DEBOUNCE_MS));
                    }
                }
                KoboEvent::SleepRequested(SleepReason::PowerButton) => {
                    pending_cover_sleep = None;
                    sleep_trigger = Some("power-button".to_string());
                }
                KoboEvent::SleepRequested(reason) => {
                    if app.prefs.sleep_cover_enabled {
                        // Debounce hall-sensor cover signals slightly so a magnetic stylus (e.g. Metapen M2)
                        // passing near the bezel never puts the device to sleep on a brief flicker.
                        pending_cover_sleep = Some((reason, now_ms + COVER_SLEEP_DEBOUNCE_MS));
                    }
                }
                KoboEvent::WakeRequested => {
                    if pending_cover_sleep.take().is_some() {
                        eprintln!("sumi-kobo sleep: cancelled brief cover/magnet pulse on WakeRequested");
                    }
                }
            }
        }

        // On-demand Wi-Fi radio lifecycle: ON only while Browse Online is open, OFF everywhere else!
        let in_online = matches!(app.screen, Screen::Online);
        if in_online && !was_online_screen {
            was_online_screen = true;
            if power_ctl.set_online_mode(true) {
                app.cancel_online_request_for_wifi("Connecting to Wi-Fi...");
            }
        } else if !in_online && was_online_screen {
            was_online_screen = false;
            power_ctl.set_online_mode(false);
        }

        app.tick(now_ms);

        // Apply live frontlight brightness/warmth adjustments from the Frontlight modal
        if let Some(fl) = app.take_frontlight_update() {
            power_ctl.set_frontlight(fl.brightness, fl.warmth);
        }
        // Retry Wi-Fi automatically if the user taps Search/Apply after a previous offline error
        if app.take_wifi_retry_request()
            && matches!(app.screen, Screen::Online)
            && power_ctl.retry_wifi()
        {
            app.cancel_online_request_for_wifi("Reconnecting to Wi-Fi...");
        }
        // Immediate sleep requested from Frontlight modal ("Sleep Now")
        if sleep_trigger.is_none() && app.take_sleep_request() {
            pending_cover_sleep = None;
            sleep_trigger = Some("menu-sleep".to_string());
        }
        if !app.prefs.sleep_cover_enabled {
            pending_cover_sleep = None;
        }

        // One-shot KX122 check whenever the user opens Settings -> Buttons (instant recovery if latched)
        let in_buttons_prefs =
            matches!(app.screen, Screen::Preferences { .. }) && app.prefs_tab == PrefsTab::Buttons;
        if in_buttons_prefs && !was_buttons_prefs {
            kx122.check_and_unlatch("settings-buttons");
            app.set_rotation_note(Some(
                kx122.status_note(display.orientation(), input.gyro_event_count()),
            ));
        }
        was_buttons_prefs = in_buttons_prefs;

        // Debounced SleepCover trigger (fires after 350 ms if magnet/cover stays closed)
        if sleep_trigger.is_none() {
            if let Some((reason, deadline)) = pending_cover_sleep {
                if now_ms >= deadline {
                    pending_cover_sleep = None;
                    sleep_trigger = Some(format!("{:?}", reason));
                }
            }
        }

        // Automatic idle suspend (matches Nickel's auto-sleep so leaving Sumi open never drains battery)
        if sleep_trigger.is_none()
            && !edge_light_active
            && !finger_on_canvas
            && !finger_ui_active
            && app.should_auto_sleep(now_ms)
        {
            sleep_trigger = Some(format!(
                "auto-sleep (idle={}s setting={})",
                app.idle_wake_secs(now_ms),
                app.prefs.auto_sleep.label()
            ));
        }

        // If the user switched RotationMode in Settings to Portrait/Landscape while in the
        // opposite orientation, schedule an immediate clean flip once fingers/pen lift!
        if pending_rotation.is_none() && !app.prefs.rotation_mode.allows(display.orientation()) {
            let target = match app.prefs.rotation_mode {
                RotationMode::PortraitOnly => Some(Orientation::Ur),
                RotationMode::LandscapeOnly => Some(Orientation::Cw),
                RotationMode::AutoAll4 | RotationMode::Locked => None,
            };
            if let Some(ori) = target {
                pending_rotation = Some((ori, now_ms));
            }
        }

        // Apply debounced 4-way rotation once settled and not mid-stroke / mid-slider drag.
        if let Some((target_ori, deadline)) = pending_rotation {
            if now_ms >= deadline
                && !app.is_stroke_or_slider_active()
                && !edge_light_active
                && !finger_on_canvas
                && !finger_ui_active
            {
                pending_rotation = None;
                if app.prefs.rotation_mode.allows(target_ori)
                    && target_ori != display.orientation()
                {
                    eprintln!(
                        "sumi-kobo rotate: {:?} -> {:?}",
                        display.orientation(),
                        target_ori
                    );
                    // Wait for any in-flight HWTCON waveform update before switching fbdev rotation!
                    display.wait_complete();
                    if display.set_orientation(target_ori) {
                        pending_fast = None;
                        let new_ori = display.orientation();
                        let new_size = new_ori.screen_size();
                        app.on_orientation_changed(new_size, &mut renderer);
                        app.set_rotation_note(Some(
                            kx122.status_note(new_ori, input.gyro_event_count()),
                        ));
                    }
                }
            }
        }

        if app.exit_requested || termination_signal_received() {
            break;
        }

        if let Some(trigger) = sleep_trigger {
            eprintln!(
                "sumi-kobo sleep: trigger={} up={}s idle={}s",
                trigger,
                now_ms / 1000,
                app.idle_wake_secs(now_ms)
            );
            pending_fast = None;
            pending_rotation = None;
            pending_cover_sleep = None;
            edge_light_active = false;
            edge_light_moved = false;
            edge_light_accum_y = 0.0;
            finger_on_canvas = false;
            finger_panned_canvas = false;
            finger_ui_active = false;
            was_online_screen = false;
            power_ctl.enter_sleep_cycle(&mut app, &mut renderer, &mut display, &mut input);
            app.set_frontlight_state(power_ctl.current_frontlight());
            // KLC kernel bug workaround: give the resumed KX122 interrupt a brief moment to settle,
            // release any stuck INT_REL latch immediately, and schedule a 1.5s follow-up check.
            if kx122.is_present() {
                std::thread::sleep(Duration::from_millis(220));
                kx122.check_and_unlatch("wake");
            }
            let wake_now = start.elapsed().as_millis() as u64;
            app.reset_idle_at(wake_now);
            app.set_rotation_note(Some(
                kx122.status_note(display.orientation(), input.gyro_event_count()),
            ));
            kx122_recheck_at_ms = kx122.is_present().then_some(wake_now + KX122_WAKE_RECHECK_MS);
            last_epdc_wake_ms = wake_now;
            last_battery_poll_ms = wake_now;
            continue;
        }

        let is_mono = app.prefs.color_theme == ColorTheme::PureInk;
        if let Some(req) = app.render_if_needed(&mut renderer) {
            if req.kind == RefreshKind::FastMono {
                pending_fast = Some(match pending_fast {
                    Some(prev) => prev.merge(req, app.screen_size),
                    None => req,
                });
            } else {
                pending_fast = None;
                match req.kind {
                    RefreshKind::CleanPartial => clean_blits = clean_blits.saturating_add(1),
                    RefreshKind::FullClean => full_blits = full_blits.saturating_add(1),
                    RefreshKind::FastMono => {}
                }
                display.blit_renderer(&renderer, req, is_mono);
                last_fast_blit_ms = now_ms;
            }
        }

        if let Some(fast_req) = pending_fast {
            if now_ms.saturating_sub(last_fast_blit_ms) >= 32 {
                pending_fast = None;
                fast_blits = fast_blits.saturating_add(1);
                display.blit_renderer(&renderer, fast_req, is_mono);
                last_fast_blit_ms = now_ms;
            }
        }
    }

    let exit_s = start.elapsed().as_secs();
    eprintln!(
        "sumi-kobo exit: up={}s bat={:?} wakeups={} blits=(fast={} clean={} full={}) gyro_ev={}",
        exit_s,
        power_ctl.read_battery(),
        poll_wakeups,
        fast_blits,
        clean_blits,
        full_blits,
        input.gyro_event_count(),
    );
    power_ctl.set_online_mode(false);
    app.flush_all_state();
    display.wait_complete();
    if display.orientation() != startup_ori {
        let _ = display.set_orientation(startup_ori);
    }
    sync_filesystem();
}
