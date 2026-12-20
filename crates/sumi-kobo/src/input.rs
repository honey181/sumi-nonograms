//! Native Linux `evdev` input engine for Kobo Libra Colour (`Monza`).
//!
//! Hardware quirks verified against upstream FBInk + KOReader (`KoboMonza`):
//! 1. **16-byte ARM32 `input_event` packets**: musl 1.2 uses 64-bit `time_t` (24-byte struct),
//!    while Kobo's 32-bit ARM Linux 4.9.77 kernel emits 16-byte packets. We decode exact 16-byte packets.
//! 2. **Unified Elan Multi-Touch + Active MPP 2.0 Stylus**:
//!    On Kobo Libra Colour (`Monza`), both capacitive fingers AND the active stylus (Metapen M2 /
//!    Kobo Stylus 2) arrive through Multi-Touch Protocol B slots (`ABS_MT_SLOT`, `ABS_MT_TRACKING_ID`,
//!    `ABS_MT_POSITION_X/Y`, `ABS_MT_PRESSURE`, `ABS_MT_TOOL_TYPE`):
//!    - `ABS_MT_TOOL_TYPE == 0` -> capacitive finger
//!    - `ABS_MT_TOOL_TYPE == 1` -> active MPP stylus pen tip
//!    - `ABS_MT_TOOL_TYPE == 2` -> eraser / tail end
//!    - `ABS_MT_TOOL_TYPE == 3` -> highlighter / barrel button
//!    - `ABS_MT_PRESSURE == 0` on a pen slot -> stylus hovering; `> 0` -> touching glass!
//! 3. **4-Way NTX G-Sensor (`EV_MSC:MSC_RAW` on the main NTX input device)**:
//!    - `0x18` (`MSC_RAW_GSENSOR_PORTRAIT_UP`)     -> `Orientation::Ur`  (Portrait Upright, buttons right)
//!    - `0x19` (`MSC_RAW_GSENSOR_LANDSCAPE_RIGHT`) -> `Orientation::Cw`  (Landscape 90° CW, buttons bottom)
//!    - `0x17` (`MSC_RAW_GSENSOR_PORTRAIT_DOWN`)   -> `Orientation::Ud`  (Portrait 180° UD, buttons left)
//!    - `0x1a` (`MSC_RAW_GSENSOR_LANDSCAPE_LEFT`)  -> `Orientation::Ccw` (Landscape 90° CCW, buttons top)
//!    - `0x1b` / `0x1c` (face down / face up)      -> ignored cleanly.

use crate::fbink::{
    sumi_close_fd, sumi_input_open_devices, sumi_poll_fds, sumi_read_bytes, SumiFbInfo,
    SumiInputDev,
};
use sumi_core::app::PhysicalButton;
use sumi_core::layout::{Orientation, PAGE_H, PAGE_W};

// FBInk INPUT_DEVICE_TYPE_E bit flags (matching fbink.h)
const INPUT_TOUCHSCREEN: u32 = 1 << 3;
const INPUT_TABLET: u32 = 1 << 5;
const INPUT_POWER_BUTTON: u32 = 1 << 16;
const INPUT_SLEEP_COVER: u32 = 1 << 17;
const INPUT_PAGINATION_BUTTONS: u32 = 1 << 18;

// Linux evdev event types
const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;
const EV_MSC: u16 = 0x04;
const EV_SW: u16 = 0x05;

// EV_SYN codes
const SYN_REPORT: u16 = 0;

// EV_KEY codes
const KEY_H: u16 = 35; // Some Kobo firmware sleep cover hall sensor
const KEY_F1: u16 = 59; // Standard NTX sleep cover hall sensor
const KEY_PAGEUP: u16 = 104;
const KEY_PAGEDOWN: u16 = 109;
const KEY_POWER: u16 = 116;
const KEY_F23: u16 = 193; // Kobo Libra physical top/back button
const KEY_F24: u16 = 194; // Kobo Libra physical bottom/forward button

// Stylus BTN_* codes
const BTN_TOOL_PEN: u16 = 320;
const BTN_TOOL_RUBBER: u16 = 321;
const BTN_TOUCH: u16 = 330;
const BTN_STYLUS: u16 = 331;
const BTN_STYLUS2: u16 = 332;

// EV_ABS codes
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_PRESSURE: u16 = 0x18;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TOOL_TYPE: u16 = 0x37;
const ABS_MT_TRACKING_ID: u16 = 0x39;
const ABS_MT_PRESSURE: u16 = 0x3a;

// Elan / Linux ABS_MT_TOOL_TYPE values (verified against KOReader input.lua)
const TOOL_TYPE_FINGER: i32 = 0;
const TOOL_TYPE_PEN: i32 = 1;
const TOOL_TYPE_ERASER: i32 = 2;
const TOOL_TYPE_HIGHLIGHTER: i32 = 3;

// EV_SW codes
const SW_LID: u16 = 0x00;

// EV_MSC codes & NTX G-sensor raw orientation values (verified against Linux input-event-codes.h,
// FBInk fbink_input_scan.h, Plato input.rs, & KOReader KoboMonza):
//   MSC_RAW = 0x03 (NOT 0x04 which is MSC_SCAN!)
const MSC_RAW: u16 = 0x03;
const MSC_RAW_GSENSOR_PORTRAIT_DOWN: i32 = 0x17;
const MSC_RAW_GSENSOR_PORTRAIT_UP: i32 = 0x18;
const MSC_RAW_GSENSOR_LANDSCAPE_RIGHT: i32 = 0x19;
const MSC_RAW_GSENSOR_LANDSCAPE_LEFT: i32 = 0x1a;

/// Hardware palm-rejection window (ms) after the last genuine stylus event.
const PALM_REJECT_MS: u64 = 350;

/// Fixed 16-byte Linux 32-bit kernel `struct input_event`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct RawInputEvent32 {
    pub tv_sec: u32,
    pub tv_usec: u32,
    pub ev_type: u16,
    pub code: u16,
    pub value: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepReason {
    PowerButton,
    SleepCoverKey(u16),
    SleepCoverLid,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum KoboEvent {
    PenDown {
        x: f32,
        y: f32,
        pressure: f32,
        raw_barrel: bool,
        raw_tail: bool,
    },
    PenMove {
        x: f32,
        y: f32,
        pressure: f32,
    },
    PenUp,
    PenHover(Option<(f32, f32)>),
    FingerDown {
        x: f32,
        y: f32,
    },
    FingerMove {
        dx: f32,
        dy: f32,
    },
    FingerUp,
    PinchZoom {
        factor: f32,
        anchor_x: f32,
        anchor_y: f32,
        pan_dx: f32,
        pan_dy: f32,
    },
    PinchEnd,
    ButtonDown(PhysicalButton),
    ButtonUp(PhysicalButton),
    SleepRequested(SleepReason),
    WakeRequested,
    Rotate(Orientation),
}

/// Fallback single-point stylus tracker used ONLY for dedicated non-touchscreen tablet devices.
#[derive(Debug, Clone, Copy, Default)]
struct StandaloneStylusState {
    in_range: bool,
    touching: bool,
    prev_touching: bool,
    raw_x: i32,
    raw_y: i32,
    raw_pressure: i32,
    has_coords: bool,
    dirty: bool,
}

#[derive(Debug, Clone, Copy)]
struct MtSlot {
    tracking_id: i32,
    tool_type: i32,
    raw_x: i32,
    raw_y: i32,
    pressure: i32,
    has_pressure: bool,
    has_coords: bool,
    screen_x: f32,
    screen_y: f32,
}

impl Default for MtSlot {
    fn default() -> Self {
        Self {
            tracking_id: -1,
            tool_type: TOOL_TYPE_FINGER,
            raw_x: 0,
            raw_y: 0,
            pressure: 0,
            has_pressure: false,
            has_coords: false,
            screen_x: 0.0,
            screen_y: 0.0,
        }
    }
}

#[derive(Debug, Default)]
struct MtTracker {
    current_slot: usize,
    slots: [MtSlot; 10],
    dirty: bool,

    // Active stylus state decoded from MT slots (`tool_type != TOOL_TYPE_FINGER`)
    mt_pen_touching: bool,
    mt_pen_hovering: bool,

    // Active finger state decoded from MT slots (`tool_type == TOOL_TYPE_FINGER`)
    single_active: bool,
    last_single: (f32, f32),
    pinch_active: bool,
    /// Suppresses stray single-finger pan moves while the trailing finger lifts after a 2-finger pinch.
    post_pinch_cooldown: bool,
    last_pinch_dist: f32,
    last_pinch_mid: (f32, f32),
}

impl MtTracker {
    fn reset_all(&mut self) {
        self.mt_pen_touching = false;
        self.mt_pen_hovering = false;
        self.single_active = false;
        self.pinch_active = false;
        self.post_pinch_cooldown = false;
        for s in &mut self.slots {
            *s = MtSlot::default();
        }
    }

    fn reset_finger_gestures(&mut self) {
        self.single_active = false;
        self.pinch_active = false;
        self.post_pinch_cooldown = false;
    }
}

pub struct KoboInput {
    devs: Vec<SumiInputDev>,
    fds: Vec<i32>,
    mt: MtTracker,
    standalone_pen: StandaloneStylusState,
    // Shared stylus button flags (may arrive on the MT touch+pen device or a companion device)
    btn_tool_pen: bool,
    btn_tool_rubber: bool,
    btn_stylus: bool,
    btn_stylus2: bool,
    last_stylus_ms: u64,
    power_down_ms: Option<u64>,
    sleep_cover_closed: bool,
    logged_events: u32,
    msc_logged: u32,
    gyro_event_count: u32,
}

impl KoboInput {
    pub fn open() -> Self {
        let mut raw = [SumiInputDev::default(); 32];
        let count = unsafe { sumi_input_open_devices(raw.as_mut_ptr(), raw.len() as i32) };
        let count = count.clamp(0, raw.len() as i32) as usize;

        let mut devs = Vec::with_capacity(count);
        let mut fds = Vec::with_capacity(count);
        for d in &raw[..count] {
            if d.fd >= 0 {
                devs.push(*d);
                fds.push(d.fd);
            }
        }

        Self::from_devs(devs, fds)
    }

    fn from_devs(devs: Vec<SumiInputDev>, fds: Vec<i32>) -> Self {
        Self {
            devs,
            fds,
            mt: MtTracker::default(),
            standalone_pen: StandaloneStylusState::default(),
            btn_tool_pen: false,
            btn_tool_rubber: false,
            btn_stylus: false,
            btn_stylus2: false,
            last_stylus_ms: 0,
            power_down_ms: None,
            sleep_cover_closed: false,
            logged_events: 0,
            msc_logged: 0,
            gyro_event_count: 0,
        }
    }

    pub fn device_count(&self) -> usize {
        self.devs.len()
    }

    pub fn gyro_event_count(&self) -> u32 {
        self.gyro_event_count
    }

    pub fn log_devices(&self) {
        for d in &self.devs {
            eprintln!(
                "sumi-kobo input: {} ({}) type=0x{:x} abs=({}..{}, {}..{}) mt=({}..{}, {}..{}) pmax={} mt_pmax={}",
                d.path_str(),
                d.name_str(),
                d.dev_type,
                d.abs_x_min,
                d.abs_x_max,
                d.abs_y_min,
                d.abs_y_max,
                d.mt_x_min,
                d.mt_x_max,
                d.mt_y_min,
                d.mt_y_max,
                d.pressure_max,
                d.mt_pressure_max,
            );
        }
    }

    /// Blocks up to `timeout_ms` (`-1` = infinite, 0% CPU) and appends decoded events to `out`.
    /// Samples `start.elapsed()` AFTER `poll()` returns so event timestamps (power hold, palm
    /// rejection) are never stale by the idle poll duration.
    pub fn poll_events(
        &mut self,
        timeout_ms: i32,
        start: &std::time::Instant,
        fb: &SumiFbInfo,
        out: &mut Vec<KoboEvent>,
    ) {
        if self.fds.is_empty() {
            return;
        }
        let mut ready_mask: u32 = 0;
        let mut err_mask: u32 = 0;
        let rc = unsafe {
            sumi_poll_fds(
                self.fds.as_ptr(),
                self.fds.len() as i32,
                timeout_ms,
                &mut ready_mask,
                &mut err_mask,
            )
        };
        if rc <= 0 {
            return;
        }
        let now_ms = start.elapsed().as_millis() as u64;
        if err_mask != 0 {
            // Drop any dead/errored evdev fd immediately so poll() can NEVER busy-spin at 100% CPU!
            let mut drop_indices = Vec::new();
            for (idx, dev) in self.devs.iter().enumerate() {
                if (err_mask & (1u32 << idx)) != 0 {
                    eprintln!(
                        "sumi-kobo input: dropping errored fd {} ({})",
                        dev.fd,
                        dev.path_str()
                    );
                    unsafe { sumi_close_fd(dev.fd) };
                    drop_indices.push(idx);
                }
            }
            for idx in drop_indices.into_iter().rev() {
                self.devs.remove(idx);
                self.fds.remove(idx);
            }
            return;
        }
        if ready_mask == 0 {
            return;
        }

        let mut buf = [0u8; 16 * 64];
        for idx in 0..self.devs.len() {
            if (ready_mask & (1u32 << idx)) == 0 {
                continue;
            }
            let dev = self.devs[idx];
            loop {
                let n = unsafe { sumi_read_bytes(dev.fd, buf.as_mut_ptr(), buf.len() as i32) };
                if n <= 0 {
                    break;
                }
                let packet_count = (n as usize) / 16;
                for p in 0..packet_count {
                    let ev = decode_event_16(&buf[p * 16..(p + 1) * 16]);
                    self.process_raw_event(&dev, ev, now_ms, fb, out);
                }
                if (n as usize) < buf.len() {
                    break;
                }
            }
        }
    }

    /// Drains any pending buffered evdev packets without emitting gestures (used right after wake).
    pub fn drain_pending(&mut self) {
        let mut buf = [0u8; 16 * 64];
        for &fd in &self.fds {
            loop {
                let n = unsafe { sumi_read_bytes(fd, buf.as_mut_ptr(), buf.len() as i32) };
                if n <= 0 {
                    break;
                }
            }
        }
        self.mt.reset_all();
        self.standalone_pen = StandaloneStylusState::default();
        self.btn_tool_pen = false;
        self.btn_tool_rubber = false;
        self.btn_stylus = false;
        self.btn_stylus2 = false;
        self.power_down_ms = None;
        self.sleep_cover_closed = false;
    }

    /// Zero-CPU standby sleep wait (used while plugged into USB/charger where MTK suspend is unsafe).
    /// Wakes on Power button, either physical Page-Turn button, or SleepCover open (when enabled).
    /// Closing a SleepCover or attaching a magnetic stylus NEVER wakes standby.
    /// Returns `true` when woken, `false` if terminated by signal.
    pub fn wait_for_wake(&mut self, fb: &SumiFbInfo, sleep_cover_enabled: bool) -> bool {
        let mut events = Vec::with_capacity(8);
        let wait_start = std::time::Instant::now();
        loop {
            if crate::fbink::termination_signal_received() {
                return false;
            }
            events.clear();
            self.poll_events(1000, &wait_start, fb, &mut events);
            for ev in &events {
                if standby_event_should_wake(*ev, sleep_cover_enabled) {
                    // Brief pause so button-up release is drained cleanly without firing Undo/Redo.
                    std::thread::sleep(std::time::Duration::from_millis(120));
                    self.drain_pending();
                    return true;
                }
            }
        }
    }

    fn process_raw_event(
        &mut self,
        dev: &SumiInputDev,
        ev: RawInputEvent32,
        now_ms: u64,
        fb: &SumiFbInfo,
        out: &mut Vec<KoboEvent>,
    ) {
        let is_tablet = (dev.dev_type & INPUT_TABLET) != 0;
        let is_touch = (dev.dev_type & INPUT_TOUCHSCREEN) != 0;
        let is_standalone_tablet = is_tablet && !is_touch && dev.mt_x_max <= dev.mt_x_min;
        let is_buttons = (dev.dev_type & INPUT_PAGINATION_BUTTONS) != 0;
        let is_power = (dev.dev_type & INPUT_POWER_BUTTON) != 0;
        let is_cover = (dev.dev_type & INPUT_SLEEP_COVER) != 0;

        match ev.ev_type {
            EV_KEY => {
                // Power button
                if ev.code == KEY_POWER && (is_power || (!is_touch && !is_tablet)) {
                    if ev.value == 1 {
                        self.power_down_ms = Some(now_ms);
                    } else if ev.value == 0 {
                        let Some(t0) = self.power_down_ms.take() else {
                            eprintln!("sumi-kobo input: ignored orphan KEY_POWER release");
                            return;
                        };
                        let held = now_ms.saturating_sub(t0);
                        eprintln!("sumi-kobo input: KEY_POWER released after {}ms", held);
                        if held < 2500 {
                            out.push(KoboEvent::SleepRequested(SleepReason::PowerButton));
                        }
                    }
                    return;
                }

                // SleepCover magnetic hall sensor (KEY_F1 or KEY_H)
                if (ev.code == KEY_F1 || ev.code == KEY_H) && is_cover {
                    eprintln!(
                        "sumi-kobo input: cover key code={} val={} (was_closed={})",
                        ev.code, ev.value, self.sleep_cover_closed
                    );
                    if ev.value == 1 && !self.sleep_cover_closed {
                        self.sleep_cover_closed = true;
                        out.push(KoboEvent::SleepRequested(SleepReason::SleepCoverKey(ev.code)));
                    } else if ev.value == 0 {
                        self.sleep_cover_closed = false;
                        out.push(KoboEvent::WakeRequested);
                    }
                    return;
                }

                // Physical page-turn buttons (4-way remapped to match KOReader rotation_map):
                //   UR  (buttons RIGHT):  F23 = Top,        F24 = Bottom
                //   CW  (buttons BOTTOM): F24 = Left/Top,   F23 = Right/Bottom (swapped)
                //   UD  (buttons LEFT):   F24 = Top,        F23 = Bottom       (swapped)
                //   CCW (buttons TOP):    F23 = Left/Top,   F24 = Right/Bottom
                if is_buttons
                    || matches!(ev.code, KEY_F23 | KEY_F24 | KEY_PAGEUP | KEY_PAGEDOWN)
                {
                    let base_btn = match ev.code {
                        KEY_F23 | KEY_PAGEUP => Some(PhysicalButton::Top),
                        KEY_F24 | KEY_PAGEDOWN => Some(PhysicalButton::Bottom),
                        _ => None,
                    };
                    if let Some(mut btn) = base_btn {
                        if matches!(
                            fb.canonical_orientation(),
                            Orientation::Cw | Orientation::Ud
                        ) {
                            btn = match btn {
                                PhysicalButton::Top => PhysicalButton::Bottom,
                                PhysicalButton::Bottom => PhysicalButton::Top,
                            };
                        }
                        if ev.value == 1 {
                            out.push(KoboEvent::ButtonDown(btn));
                        } else if ev.value == 0 {
                            out.push(KoboEvent::ButtonUp(btn));
                        }
                        return;
                    }
                }

                // Active stylus side / tail / tool buttons
                match ev.code {
                    BTN_TOOL_PEN => {
                        self.btn_tool_pen = ev.value != 0;
                        if ev.value != 0 {
                            self.last_stylus_ms = now_ms;
                        }
                        if is_standalone_tablet {
                            self.standalone_pen.in_range = ev.value != 0;
                            if ev.value == 0 {
                                self.standalone_pen.touching = false;
                            }
                            self.standalone_pen.dirty = true;
                        } else {
                            self.mt.dirty = true;
                        }
                    }
                    BTN_TOOL_RUBBER => {
                        self.btn_tool_rubber = ev.value != 0;
                        if ev.value != 0 {
                            self.last_stylus_ms = now_ms;
                        }
                        if is_standalone_tablet {
                            self.standalone_pen.in_range = ev.value != 0 || self.btn_tool_pen;
                            if ev.value == 0 {
                                self.standalone_pen.touching = false;
                            }
                            self.standalone_pen.dirty = true;
                        } else {
                            self.mt.dirty = true;
                        }
                    }
                    BTN_STYLUS => {
                        self.btn_stylus = ev.value != 0;
                        if ev.value != 0 {
                            self.last_stylus_ms = now_ms;
                        }
                        if is_standalone_tablet {
                            self.standalone_pen.dirty = true;
                        }
                    }
                    BTN_STYLUS2 => {
                        self.btn_stylus2 = ev.value != 0;
                        if ev.value != 0 {
                            self.last_stylus_ms = now_ms;
                        }
                        if is_standalone_tablet {
                            self.standalone_pen.dirty = true;
                        }
                    }
                    BTN_TOUCH => {
                        // CRITICAL: On combined Monza touchscreen+stylus devices, BTN_TOUCH fires for
                        // BOTH fingers and stylus — NEVER let it activate standalone_pen or palm rejection!
                        if is_standalone_tablet {
                            self.standalone_pen.touching = ev.value != 0;
                            if ev.value != 0 {
                                self.standalone_pen.in_range = true;
                                self.last_stylus_ms = now_ms;
                            }
                            self.standalone_pen.dirty = true;
                        }
                    }
                    _ => {}
                }
            }

            EV_SW => {
                if ev.code == SW_LID && is_cover {
                    eprintln!(
                        "sumi-kobo input: SW_LID val={} (was_closed={})",
                        ev.value, self.sleep_cover_closed
                    );
                    if ev.value == 1 && !self.sleep_cover_closed {
                        self.sleep_cover_closed = true;
                        out.push(KoboEvent::SleepRequested(SleepReason::SleepCoverLid));
                    } else if ev.value == 0 {
                        self.sleep_cover_closed = false;
                        out.push(KoboEvent::WakeRequested);
                    }
                }
            }

            EV_MSC => {
                // On Kobo Libra Colour (Monza), synthetic NTX G-sensor events arrive as
                // EV_MSC:MSC_RAW (code 0x03) on the main NTX input device (event0 / gpio-keys).
                if self.msc_logged < 40 {
                    self.msc_logged += 1;
                    eprintln!(
                        "sumi-kobo msc: {} code=0x{:02x} value=0x{:02x}",
                        dev.path_str(),
                        ev.code,
                        ev.value
                    );
                }
                if ev.code == MSC_RAW {
                    let ori = match ev.value {
                        MSC_RAW_GSENSOR_PORTRAIT_UP => Some(Orientation::Ur),
                        MSC_RAW_GSENSOR_LANDSCAPE_RIGHT => Some(Orientation::Cw),
                        MSC_RAW_GSENSOR_PORTRAIT_DOWN => Some(Orientation::Ud),
                        MSC_RAW_GSENSOR_LANDSCAPE_LEFT => Some(Orientation::Ccw),
                        _ => None, // Ignore 0x1b (face down) and 0x1c (face up)
                    };
                    if let Some(ori) = ori {
                        self.gyro_event_count = self.gyro_event_count.saturating_add(1);
                        eprintln!(
                            "sumi-kobo gyro: {} MSC_RAW=0x{:02x} -> {:?} (#{})",
                            dev.path_str(),
                            ev.value,
                            ori,
                            self.gyro_event_count
                        );
                        out.push(KoboEvent::Rotate(ori));
                    }
                }
            }

            EV_ABS => {
                // Dedicated non-MT tablet fallback (e.g., separate stylus event node)
                if is_standalone_tablet && matches!(ev.code, ABS_X | ABS_Y | ABS_PRESSURE) {
                    match ev.code {
                        ABS_X => {
                            self.standalone_pen.raw_x = ev.value;
                            self.standalone_pen.has_coords = true;
                            self.standalone_pen.in_range = true;
                            self.last_stylus_ms = now_ms;
                            self.standalone_pen.dirty = true;
                        }
                        ABS_Y => {
                            self.standalone_pen.raw_y = ev.value;
                            self.standalone_pen.has_coords = true;
                            self.standalone_pen.in_range = true;
                            self.last_stylus_ms = now_ms;
                            self.standalone_pen.dirty = true;
                        }
                        ABS_PRESSURE => {
                            self.standalone_pen.raw_pressure = ev.value;
                            self.last_stylus_ms = now_ms;
                            self.standalone_pen.dirty = true;
                        }
                        _ => {}
                    }
                    return;
                }

                // Unified Multi-Touch Protocol B (Kobo Libra Colour / Monza Elan fingers + MPP stylus)
                if is_touch || is_tablet {
                    match ev.code {
                        ABS_MT_SLOT => {
                            let s = ev.value.clamp(0, (self.mt.slots.len() - 1) as i32) as usize;
                            self.mt.current_slot = s;
                        }
                        ABS_MT_TRACKING_ID => {
                            let slot = &mut self.mt.slots[self.mt.current_slot];
                            if ev.value < 0 {
                                slot.tracking_id = -1;
                                slot.tool_type = TOOL_TYPE_FINGER;
                                slot.pressure = 0;
                                slot.has_pressure = false;
                            } else {
                                slot.tracking_id = ev.value;
                            }
                            self.mt.dirty = true;
                        }
                        ABS_MT_TOOL_TYPE => {
                            let slot = &mut self.mt.slots[self.mt.current_slot];
                            slot.tool_type = ev.value;
                            if ev.value != TOOL_TYPE_FINGER {
                                self.last_stylus_ms = now_ms;
                            }
                            self.mt.dirty = true;
                        }
                        ABS_MT_POSITION_X => {
                            let slot = &mut self.mt.slots[self.mt.current_slot];
                            slot.raw_x = ev.value;
                            slot.has_coords = true;
                            self.mt.dirty = true;
                        }
                        ABS_MT_POSITION_Y => {
                            let slot = &mut self.mt.slots[self.mt.current_slot];
                            slot.raw_y = ev.value;
                            slot.has_coords = true;
                            self.mt.dirty = true;
                        }
                        ABS_MT_PRESSURE => {
                            let slot = &mut self.mt.slots[self.mt.current_slot];
                            slot.pressure = ev.value;
                            slot.has_pressure = true;
                            self.mt.dirty = true;
                        }
                        _ => {}
                    }
                }
            }

            EV_SYN if ev.code == SYN_REPORT => {
                if self.standalone_pen.dirty {
                    self.flush_standalone_pen(dev, fb, out);
                }
                if self.mt.dirty {
                    self.flush_mt_frame(dev, now_ms, fb, out);
                }
            }

            _ => {}
        }
    }

    fn flush_standalone_pen(
        &mut self,
        dev: &SumiInputDev,
        fb: &SumiFbInfo,
        out: &mut Vec<KoboEvent>,
    ) {
        self.standalone_pen.dirty = false;

        if !self.standalone_pen.in_range && !self.standalone_pen.touching {
            if self.standalone_pen.prev_touching {
                self.standalone_pen.prev_touching = false;
                out.push(KoboEvent::PenUp);
            }
            out.push(KoboEvent::PenHover(None));
            return;
        }
        if !self.standalone_pen.has_coords {
            return;
        }

        let (sx, sy) = map_sensor_to_screen(
            self.standalone_pen.raw_x,
            self.standalone_pen.raw_y,
            dev.abs_x_min,
            dev.abs_x_max,
            dev.abs_y_min,
            dev.abs_y_max,
            fb,
        );
        let pressure = if dev.pressure_max > 0 {
            (self.standalone_pen.raw_pressure as f32 / dev.pressure_max as f32).clamp(0.15, 1.0)
        } else {
            0.65
        };
        let raw_barrel = self.btn_stylus;
        let raw_tail = self.btn_stylus2 || self.btn_tool_rubber;

        if self.mt.single_active {
            self.mt.single_active = false;
            out.push(KoboEvent::FingerUp);
        }
        if self.mt.pinch_active {
            self.mt.pinch_active = false;
            out.push(KoboEvent::PinchEnd);
        }
        self.mt.reset_finger_gestures();

        match (self.standalone_pen.prev_touching, self.standalone_pen.touching) {
            (false, true) => {
                self.standalone_pen.prev_touching = true;
                out.push(KoboEvent::PenDown {
                    x: sx,
                    y: sy,
                    pressure,
                    raw_barrel,
                    raw_tail,
                });
            }
            (true, true) => {
                out.push(KoboEvent::PenMove {
                    x: sx,
                    y: sy,
                    pressure,
                });
            }
            (true, false) => {
                self.standalone_pen.prev_touching = false;
                out.push(KoboEvent::PenUp);
            }
            (false, false) => {
                out.push(KoboEvent::PenHover(Some((sx, sy))));
            }
        }
    }

    fn flush_mt_frame(
        &mut self,
        dev: &SumiInputDev,
        now_ms: u64,
        fb: &SumiFbInfo,
        out: &mut Vec<KoboEvent>,
    ) {
        self.mt.dirty = false;

        let (min_x, max_x, min_y, max_y) =
            if dev.mt_x_max > dev.mt_x_min && dev.mt_y_max > dev.mt_y_min {
                (dev.mt_x_min, dev.mt_x_max, dev.mt_y_min, dev.mt_y_max)
            } else {
                (dev.abs_x_min, dev.abs_x_max, dev.abs_y_min, dev.abs_y_max)
            };

        let mut explicit_pen: Option<MtSlot> = None;
        let mut hint_pen: Option<MtSlot> = None;
        let mut fingers: Vec<(f32, f32)> = Vec::with_capacity(4);
        let pen_key_hint = self.btn_tool_pen || self.btn_tool_rubber;

        for slot in &mut self.mt.slots {
            if slot.tracking_id < 0 || !slot.has_coords {
                continue;
            }
            let (sx, sy) =
                map_sensor_to_screen(slot.raw_x, slot.raw_y, min_x, max_x, min_y, max_y, fb);
            slot.screen_x = sx;
            slot.screen_y = sy;

            let is_explicit_pen = matches!(
                slot.tool_type,
                TOOL_TYPE_PEN | TOOL_TYPE_ERASER | TOOL_TYPE_HIGHLIGHTER
            );
            if is_explicit_pen {
                if explicit_pen.is_none() {
                    explicit_pen = Some(*slot);
                }
            } else if pen_key_hint {
                if hint_pen.is_none() {
                    hint_pen = Some(*slot);
                }
            } else {
                fingers.push((sx, sy));
            }
        }
        let active_pen = explicit_pen.or(hint_pen);

        // 1. Handle active stylus slot (takes priority over fingers & activates palm rejection)
        if let Some(pen) = active_pen {
            self.last_stylus_ms = now_ms;

            // Cancel any in-flight finger gesture immediately when stylus enters proximity
            if self.mt.single_active {
                self.mt.single_active = false;
                out.push(KoboEvent::FingerUp);
            }
            if self.mt.pinch_active {
                self.mt.pinch_active = false;
                out.push(KoboEvent::PinchEnd);
            }
            self.mt.post_pinch_cooldown = false;

            // On Monza Elan panels, ABS_MT_PRESSURE == 0 indicates pen hover, > 0 indicates contact!
            let touching_now = if pen.has_pressure || dev.mt_pressure_max > 0 {
                pen.pressure > 0
            } else {
                true
            };

            let norm_pressure = if dev.mt_pressure_max > 0 && pen.pressure > 0 {
                (pen.pressure as f32 / dev.mt_pressure_max as f32).clamp(0.15, 1.0)
            } else {
                0.65
            };

            let raw_barrel = self.btn_stylus || pen.tool_type == TOOL_TYPE_HIGHLIGHTER;
            let raw_tail =
                self.btn_stylus2 || self.btn_tool_rubber || pen.tool_type == TOOL_TYPE_ERASER;

            match (self.mt.mt_pen_touching, touching_now) {
                (false, true) => {
                    self.mt.mt_pen_touching = true;
                    self.mt.mt_pen_hovering = false;
                    if self.logged_events < 20 {
                        self.logged_events += 1;
                        eprintln!(
                            "sumi-kobo pen down: ({:.1},{:.1}) tool={} p={} barrel={} tail={}",
                            pen.screen_x,
                            pen.screen_y,
                            pen.tool_type,
                            pen.pressure,
                            raw_barrel,
                            raw_tail
                        );
                    }
                    out.push(KoboEvent::PenDown {
                        x: pen.screen_x,
                        y: pen.screen_y,
                        pressure: norm_pressure,
                        raw_barrel,
                        raw_tail,
                    });
                }
                (true, true) => {
                    out.push(KoboEvent::PenMove {
                        x: pen.screen_x,
                        y: pen.screen_y,
                        pressure: norm_pressure,
                    });
                }
                (true, false) => {
                    self.mt.mt_pen_touching = false;
                    self.mt.mt_pen_hovering = true;
                    out.push(KoboEvent::PenUp);
                    out.push(KoboEvent::PenHover(Some((pen.screen_x, pen.screen_y))));
                }
                (false, false) => {
                    self.mt.mt_pen_hovering = true;
                    out.push(KoboEvent::PenHover(Some((pen.screen_x, pen.screen_y))));
                }
            }
            return;
        }

        // Stylus left proximity completely
        if self.mt.mt_pen_touching {
            self.mt.mt_pen_touching = false;
            out.push(KoboEvent::PenUp);
        }
        if self.mt.mt_pen_hovering {
            self.mt.mt_pen_hovering = false;
            out.push(KoboEvent::PenHover(None));
        }

        // 2. Palm rejection window (only active after a genuine stylus slot / tool event!)
        let palm_blocked = self.standalone_pen.in_range
            || self.standalone_pen.touching
            || (self.last_stylus_ms > 0
                && now_ms.saturating_sub(self.last_stylus_ms) < PALM_REJECT_MS);
        if palm_blocked {
            if self.mt.single_active {
                self.mt.single_active = false;
                out.push(KoboEvent::FingerUp);
            }
            if self.mt.pinch_active {
                self.mt.pinch_active = false;
                out.push(KoboEvent::PinchEnd);
            }
            self.mt.post_pinch_cooldown = false;
            return;
        }

        // 3. Route capacitive fingers
        match fingers.len() {
            0 => {
                if self.mt.single_active {
                    self.mt.single_active = false;
                    out.push(KoboEvent::FingerUp);
                }
                if self.mt.pinch_active {
                    self.mt.pinch_active = false;
                    out.push(KoboEvent::PinchEnd);
                }
                self.mt.post_pinch_cooldown = false;
            }
            1 => {
                let (x, y) = fingers[0];
                if self.mt.pinch_active {
                    // Coming out of 2-finger pinch: fire PinchEnd once and ignore the trailing
                    // single finger until all fingers leave the glass so it never triggers a stray pan.
                    self.mt.pinch_active = false;
                    self.mt.post_pinch_cooldown = true;
                    self.mt.last_single = (x, y);
                    out.push(KoboEvent::PinchEnd);
                } else if self.mt.post_pinch_cooldown {
                    // Still waiting for trailing pinch finger to lift off the glass.
                    self.mt.last_single = (x, y);
                } else if !self.mt.single_active {
                    self.mt.single_active = true;
                    self.mt.last_single = (x, y);
                    if self.logged_events < 20 {
                        self.logged_events += 1;
                        eprintln!("sumi-kobo finger down: ({:.1},{:.1})", x, y);
                    }
                    out.push(KoboEvent::FingerDown { x, y });
                } else {
                    let dx = x - self.mt.last_single.0;
                    let dy = y - self.mt.last_single.1;
                    if dx.hypot(dy) >= 6.0 {
                        self.mt.last_single = (x, y);
                        out.push(KoboEvent::FingerMove { dx, dy });
                    }
                }
            }
            _ => {
                self.mt.post_pinch_cooldown = false;
                if self.mt.single_active {
                    self.mt.single_active = false;
                    out.push(KoboEvent::FingerUp);
                }
                let p0 = fingers[0];
                let p1 = fingers[1];
                let dist = (p1.0 - p0.0).hypot(p1.1 - p0.1).max(20.0);
                let mid = ((p0.0 + p1.0) * 0.5, (p0.1 + p1.1) * 0.5);

                if !self.mt.pinch_active {
                    self.mt.pinch_active = true;
                    self.mt.last_pinch_dist = dist;
                    self.mt.last_pinch_mid = mid;
                } else {
                    let factor = dist / self.mt.last_pinch_dist.max(20.0);
                    let pan_dx = mid.0 - self.mt.last_pinch_mid.0;
                    let pan_dy = mid.1 - self.mt.last_pinch_mid.1;
                    if (factor - 1.0).abs() >= 0.045 || pan_dx.hypot(pan_dy) >= 14.0 {
                        self.mt.last_pinch_dist = dist;
                        self.mt.last_pinch_mid = mid;
                        out.push(KoboEvent::PinchZoom {
                            factor,
                            anchor_x: mid.0,
                            anchor_y: mid.1,
                            pan_dx,
                            pan_dy,
                        });
                    }
                }
            }
        }
    }
}

impl Drop for KoboInput {
    fn drop(&mut self) {
        for &fd in &self.fds {
            unsafe { sumi_close_fd(fd) };
        }
    }
}

pub fn standby_event_should_wake(ev: KoboEvent, sleep_cover_enabled: bool) -> bool {
    matches!(
        ev,
        KoboEvent::SleepRequested(SleepReason::PowerButton) | KoboEvent::ButtonDown(_)
    ) || (sleep_cover_enabled && matches!(ev, KoboEvent::WakeRequested))
}

pub fn decode_event_16(bytes: &[u8]) -> RawInputEvent32 {
    RawInputEvent32 {
        tv_sec: u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        tv_usec: u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
        ev_type: u16::from_le_bytes([bytes[8], bytes[9]]),
        code: u16::from_le_bytes([bytes[10], bytes[11]]),
        value: i32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
    }
}

/// Maps raw evdev sensor coordinates `(rx, ry)` into current rotated screen pixels
/// across all 4 orientations (`UR`, `CW`, `UD`, `CCW`), verified against KOReader's
/// `KoboMonza` `adjustABS_SwitchAxesAndMirrorY` + `GestureDetector:translateCoordinates`.
pub fn map_sensor_to_screen(
    rx: i32,
    ry: i32,
    min_x: i32,
    max_x: i32,
    min_y: i32,
    max_y: i32,
    fb: &SumiFbInfo,
) -> (f32, f32) {
    let vw = fb.view_width.max(1) as f32;
    let vh = fb.view_height.max(1) as f32;
    // Physical panel portrait dimensions (sensor axes never rotate when fb rotates).
    let phys_pw = (fb.view_width.min(fb.view_height).max(1) as f32).max(PAGE_W as f32 * 0.5);
    let phys_ph = (fb.view_width.max(fb.view_height).max(1) as f32).max(PAGE_H as f32 * 0.5);

    let span_x = (max_x - min_x) as f32;
    let span_y = (max_y - min_y) as f32;

    let mut u = if span_x > 1.0 {
        (rx - min_x) as f32 / span_x
    } else {
        rx as f32 / if fb.touch_swap_axes != 0 { phys_ph } else { phys_pw }
    };
    let mut v = if span_y > 1.0 {
        (ry - min_y) as f32 / span_y
    } else {
        ry as f32 / if fb.touch_swap_axes != 0 { phys_pw } else { phys_ph }
    };

    // 1. Canonical Portrait UR coordinates (u, v) in [0, 1]^2
    if fb.touch_swap_axes != 0 {
        std::mem::swap(&mut u, &mut v);
    }
    if fb.touch_mirror_x != 0 {
        u = 1.0 - u;
    }
    if fb.touch_mirror_y != 0 {
        v = 1.0 - v;
    }

    // 2. Rotate canonical (u, v) into current framebuffer orientation
    let (ru, rv) = match fb.canonical_orientation() {
        Orientation::Ur => (u, v),
        Orientation::Cw => (1.0 - v, u),
        Orientation::Ud => (1.0 - u, 1.0 - v),
        Orientation::Ccw => (v, 1.0 - u),
    };

    (
        ru.clamp(0.0, 1.0) * (vw - 1.0),
        rv.clamp(0.0, 1.0) * (vh - 1.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monza_fb() -> SumiFbInfo {
        SumiFbInfo {
            fbfd: 1,
            view_width: 1264,
            view_height: 1680,
            has_color_panel: 1,
            is_mtk: 1,
            current_rota: 1,
            rota_ur: 1,
            rota_cw: 0,
            rota_ud: 3,
            rota_ccw: 2,
            touch_swap_axes: 1,
            touch_mirror_x: 0,
            touch_mirror_y: 1,
        }
    }

    fn monza_combined_elan_dev() -> SumiInputDev {
        SumiInputDev {
            dev_type: INPUT_TOUCHSCREEN | INPUT_TABLET,
            mt_x_max: 1680,
            mt_y_max: 1264,
            mt_pressure_max: 4095,
            ..Default::default()
        }
    }

    fn monza_ntx_buttons_dev() -> SumiInputDev {
        SumiInputDev {
            dev_type: INPUT_PAGINATION_BUTTONS | INPUT_POWER_BUTTON | INPUT_SLEEP_COVER,
            ..Default::default()
        }
    }

    fn ev(ev_type: u16, code: u16, value: i32) -> RawInputEvent32 {
        RawInputEvent32 {
            tv_sec: 0,
            tv_usec: 0,
            ev_type,
            code,
            value,
        }
    }

    #[test]
    fn raw_input_event_is_exact_16_bytes() {
        assert_eq!(std::mem::size_of::<RawInputEvent32>(), 16);
    }

    #[test]
    fn monza_4_way_touch_mapping_all_corners() {
        // Canonical UR corners in raw Monza Elan sensor space:
        //   UR Top-Left     (u=0, v=0): raw (1680, 0)
        //   UR Top-Right    (u=1, v=0): raw (1680, 1264)
        //   UR Bottom-Left  (u=0, v=1): raw (0, 0)
        //   UR Bottom-Right (u=1, v=1): raw (0, 1264)
        let mut fb = monza_fb();

        // 1. UR (1264 x 1680)
        let (x, y) = map_sensor_to_screen(1680, 0, 0, 1680, 0, 1264, &fb);
        assert!(x < 1.0 && y < 1.0, "UR TL got ({}, {})", x, y);
        let (x, y) = map_sensor_to_screen(0, 1264, 0, 1680, 0, 1264, &fb);
        assert!((x - 1263.0).abs() < 1.0 && (y - 1679.0).abs() < 1.0);

        // 2. UD (1264 x 1680, 180 deg)
        fb.current_rota = fb.rota_ud;
        let (x, y) = map_sensor_to_screen(1680, 0, 0, 1680, 0, 1264, &fb);
        assert!((x - 1263.0).abs() < 1.0 && (y - 1679.0).abs() < 1.0);

        // 3. CW (1680 x 1264, 90 deg CW: UR bottom-left (0, 0) becomes new top-left (0, 0)!)
        fb.current_rota = fb.rota_cw;
        fb.view_width = 1680;
        fb.view_height = 1264;
        let (x, y) = map_sensor_to_screen(0, 0, 0, 1680, 0, 1264, &fb);
        assert!(x < 1.0 && y < 1.0, "CW TL got ({}, {})", x, y);
        let (x, y) = map_sensor_to_screen(1680, 0, 0, 1680, 0, 1264, &fb);
        assert!((x - 1679.0).abs() < 1.0 && y < 1.0, "CW TR got ({}, {})", x, y);
        let (x, y) = map_sensor_to_screen(1680, 1264, 0, 1680, 0, 1264, &fb);
        assert!((x - 1679.0).abs() < 1.0 && (y - 1263.0).abs() < 1.0, "CW BR got ({}, {})", x, y);

        // 4. CCW (1680 x 1264, 90 deg CCW: UR top-right (1680, 1264) becomes new top-left (0, 0)!)
        fb.current_rota = fb.rota_ccw;
        let (x, y) = map_sensor_to_screen(1680, 1264, 0, 1680, 0, 1264, &fb);
        assert!(x < 1.0 && y < 1.0, "CCW TL got ({}, {})", x, y);
        let (x, y) = map_sensor_to_screen(0, 1264, 0, 1680, 0, 1264, &fb);
        assert!((x - 1679.0).abs() < 1.0 && y < 1.0, "CCW TR got ({}, {})", x, y);
        let (x, y) = map_sensor_to_screen(0, 0, 0, 1680, 0, 1264, &fb);
        assert!((x - 1679.0).abs() < 1.0 && (y - 1263.0).abs() < 1.0, "CCW BR got ({}, {})", x, y);
    }

    #[test]
    fn monza_ntx_gsensor_msc_raw_decodes_all_4_orientations_and_ignores_face_up_down() {
        assert_eq!(MSC_RAW, 0x03, "Linux MSC_RAW MUST be 0x03 (0x04 is MSC_SCAN!)");
        let fb = monza_fb();
        let ntx = monza_ntx_buttons_dev();
        let mut inp = KoboInput::from_devs(vec![], vec![]);
        let mut out = Vec::new();

        for (code, expected) in [
            (0x18, Some(Orientation::Ur)),
            (0x19, Some(Orientation::Cw)),
            (0x17, Some(Orientation::Ud)),
            (0x1a, Some(Orientation::Ccw)),
            (0x1b, None),
            (0x1c, None),
        ] {
            out.clear();
            inp.process_raw_event(&ntx, ev(EV_MSC, MSC_RAW, code), 500, &fb, &mut out);
            match expected {
                Some(ori) => assert_eq!(out, vec![KoboEvent::Rotate(ori)]),
                None => assert!(out.is_empty(), "expected ignore for 0x{:x}, got {:?}", code, out),
            }
        }
    }

    #[test]
    fn monza_page_buttons_remap_across_all_4_orientations() {
        let mut fb = monza_fb();
        let ntx = monza_ntx_buttons_dev();
        let mut inp = KoboInput::from_devs(vec![], vec![]);
        let mut out = Vec::new();

        for (rota, expect_f23) in [
            (fb.rota_ur, PhysicalButton::Top),
            (fb.rota_cw, PhysicalButton::Bottom),
            (fb.rota_ud, PhysicalButton::Bottom),
            (fb.rota_ccw, PhysicalButton::Top),
        ] {
            fb.current_rota = rota;
            out.clear();
            inp.process_raw_event(&ntx, ev(EV_KEY, KEY_F23, 1), 100, &fb, &mut out);
            assert_eq!(out, vec![KoboEvent::ButtonDown(expect_f23)]);
        }
    }

    #[test]
    fn monza_combined_elan_finger_and_stylus_protocol_b() {
        let fb = monza_fb();
        let dev = monza_combined_elan_dev();
        let mut inp = KoboInput::from_devs(vec![], vec![]);
        let mut out = Vec::new();

        // 1. Finger tap (with BTN_TOUCH interleaved — must NOT trigger palm rejection!)
        for e in [
            ev(EV_ABS, ABS_MT_SLOT, 0),
            ev(EV_ABS, ABS_MT_TRACKING_ID, 42),
            ev(EV_ABS, ABS_MT_TOOL_TYPE, TOOL_TYPE_FINGER),
            ev(EV_ABS, ABS_MT_POSITION_X, 1600), // near top
            ev(EV_ABS, ABS_MT_POSITION_Y, 600),  // middle-x
            ev(EV_KEY, BTN_TOUCH, 1),
            ev(EV_SYN, SYN_REPORT, 0),
        ] {
            inp.process_raw_event(&dev, e, 1000, &fb, &mut out);
        }
        assert!(matches!(out.as_slice(), [KoboEvent::FingerDown { .. }]), "got {:?}", out);
        out.clear();

        // Finger lift
        for e in [
            ev(EV_ABS, ABS_MT_TRACKING_ID, -1),
            ev(EV_KEY, BTN_TOUCH, 0),
            ev(EV_SYN, SYN_REPORT, 0),
        ] {
            inp.process_raw_event(&dev, e, 1040, &fb, &mut out);
        }
        assert!(matches!(out.as_slice(), [KoboEvent::FingerUp]), "got {:?}", out);
        out.clear();

        // 2. Active MPP Stylus hover (TOOL_TYPE_PEN + ABS_MT_PRESSURE == 0)
        for e in [
            ev(EV_ABS, ABS_MT_SLOT, 0),
            ev(EV_ABS, ABS_MT_TRACKING_ID, 99),
            ev(EV_ABS, ABS_MT_TOOL_TYPE, TOOL_TYPE_PEN),
            ev(EV_ABS, ABS_MT_POSITION_X, 840),
            ev(EV_ABS, ABS_MT_POSITION_Y, 632),
            ev(EV_ABS, ABS_MT_PRESSURE, 0),
            ev(EV_SYN, SYN_REPORT, 0),
        ] {
            inp.process_raw_event(&dev, e, 2000, &fb, &mut out);
        }
        assert!(matches!(out.as_slice(), [KoboEvent::PenHover(Some(_))]), "got {:?}", out);
        out.clear();

        // 3. Stylus touches glass with tail button (`BTN_STYLUS2`) pressed
        for e in [
            ev(EV_KEY, BTN_STYLUS2, 1),
            ev(EV_ABS, ABS_MT_PRESSURE, 2048),
            ev(EV_SYN, SYN_REPORT, 0),
        ] {
            inp.process_raw_event(&dev, e, 2020, &fb, &mut out);
        }
        assert!(
            matches!(
                out.as_slice(),
                [KoboEvent::PenDown { raw_barrel: false, raw_tail: true, .. }]
            ),
            "got {:?}",
            out
        );
        out.clear();

        // 4. Stylus lifts back into hover (`ABS_MT_PRESSURE == 0`)
        for e in [
            ev(EV_ABS, ABS_MT_PRESSURE, 0),
            ev(EV_SYN, SYN_REPORT, 0),
        ] {
            inp.process_raw_event(&dev, e, 2060, &fb, &mut out);
        }
        assert!(
            matches!(out.as_slice(), [KoboEvent::PenUp, KoboEvent::PenHover(Some(_))]),
            "got {:?}",
            out
        );
    }

    #[test]
    fn uneven_pinch_release_emits_pinch_end_without_stray_pan() {
        let fb = monza_fb();
        let dev = monza_combined_elan_dev();
        let mut inp = KoboInput::from_devs(vec![], vec![]);
        let mut out = Vec::new();

        // Touch down 2 fingers (slots 0 and 1)
        for e in [
            ev(EV_ABS, ABS_MT_SLOT, 0),
            ev(EV_ABS, ABS_MT_TRACKING_ID, 10),
            ev(EV_ABS, ABS_MT_TOOL_TYPE, TOOL_TYPE_FINGER),
            ev(EV_ABS, ABS_MT_POSITION_X, 900),
            ev(EV_ABS, ABS_MT_POSITION_Y, 400),
            ev(EV_ABS, ABS_MT_SLOT, 1),
            ev(EV_ABS, ABS_MT_TRACKING_ID, 11),
            ev(EV_ABS, ABS_MT_TOOL_TYPE, TOOL_TYPE_FINGER),
            ev(EV_ABS, ABS_MT_POSITION_X, 700),
            ev(EV_ABS, ABS_MT_POSITION_Y, 800),
            ev(EV_SYN, SYN_REPORT, 0),
        ] {
            inp.process_raw_event(&dev, e, 100, &fb, &mut out);
        }
        out.clear();

        // Spread fingers -> PinchZoom
        for e in [
            ev(EV_ABS, ABS_MT_SLOT, 0),
            ev(EV_ABS, ABS_MT_POSITION_X, 1100),
            ev(EV_ABS, ABS_MT_POSITION_Y, 200),
            ev(EV_ABS, ABS_MT_SLOT, 1),
            ev(EV_ABS, ABS_MT_POSITION_X, 500),
            ev(EV_ABS, ABS_MT_POSITION_Y, 1000),
            ev(EV_SYN, SYN_REPORT, 0),
        ] {
            inp.process_raw_event(&dev, e, 130, &fb, &mut out);
        }
        assert!(matches!(out.as_slice(), [KoboEvent::PinchZoom { .. }]), "got {:?}", out);
        out.clear();

        // Lift ONLY slot 1 first (uneven release!), then drift slot 0 slightly before lifting slot 0!
        for e in [
            ev(EV_ABS, ABS_MT_SLOT, 1),
            ev(EV_ABS, ABS_MT_TRACKING_ID, -1),
            ev(EV_SYN, SYN_REPORT, 0),
        ] {
            inp.process_raw_event(&dev, e, 160, &fb, &mut out);
        }
        assert!(matches!(out.as_slice(), [KoboEvent::PinchEnd]), "got {:?}", out);
        out.clear();

        // Trailing finger drifts 40px before leaving glass -> MUST NOT emit FingerDown or FingerMove!
        for e in [
            ev(EV_ABS, ABS_MT_SLOT, 0),
            ev(EV_ABS, ABS_MT_POSITION_X, 1040),
            ev(EV_ABS, ABS_MT_POSITION_Y, 260),
            ev(EV_SYN, SYN_REPORT, 0),
        ] {
            inp.process_raw_event(&dev, e, 180, &fb, &mut out);
        }
        assert!(out.is_empty(), "trailing pinch finger must NOT emit stray pan: {:?}", out);

        // Now lift slot 0 completely -> cooldown clears cleanly!
        for e in [
            ev(EV_ABS, ABS_MT_SLOT, 0),
            ev(EV_ABS, ABS_MT_TRACKING_ID, -1),
            ev(EV_SYN, SYN_REPORT, 0),
        ] {
            inp.process_raw_event(&dev, e, 200, &fb, &mut out);
        }
        assert!(out.is_empty(), "expected clean release, got {:?}", out);
    }

    #[test]
    fn orphan_power_release_never_triggers_sleep() {
        let fb = monza_fb();
        let pwr = SumiInputDev {
            dev_type: INPUT_POWER_BUTTON,
            ..Default::default()
        };
        let mut inp = KoboInput::from_devs(vec![pwr], vec![-1]);
        let mut out = Vec::new();

        // Orphan KEY_POWER release (e.g., releasing Power >140ms after wake) must NOT sleep!
        inp.process_raw_event(&pwr, ev(EV_KEY, KEY_POWER, 0), 500, &fb, &mut out);
        assert!(out.is_empty(), "orphan power release must be ignored: {:?}", out);

        // Genuine short Power press (down -> up within 2.5s) MUST sleep.
        inp.process_raw_event(&pwr, ev(EV_KEY, KEY_POWER, 1), 1000, &fb, &mut out);
        inp.process_raw_event(&pwr, ev(EV_KEY, KEY_POWER, 0), 1150, &fb, &mut out);
        assert_eq!(out, vec![KoboEvent::SleepRequested(SleepReason::PowerButton)]);
    }

    #[test]
    fn standby_wake_ignores_cover_close_and_respects_sleep_cover_toggle() {
        // Closing SleepCover or magnetic stylus near bezel must NEVER wake standby
        assert!(!standby_event_should_wake(
            KoboEvent::SleepRequested(SleepReason::SleepCoverKey(KEY_F1)),
            true
        ));
        assert!(!standby_event_should_wake(
            KoboEvent::SleepRequested(SleepReason::SleepCoverLid),
            true
        ));
        // Opening SleepCover wakes ONLY when sleep_cover_enabled is true
        assert!(standby_event_should_wake(KoboEvent::WakeRequested, true));
        assert!(!standby_event_should_wake(KoboEvent::WakeRequested, false));
        // Power button and page-turn buttons always wake standby
        assert!(standby_event_should_wake(
            KoboEvent::SleepRequested(SleepReason::PowerButton),
            false
        ));
        assert!(standby_event_should_wake(
            KoboEvent::ButtonDown(PhysicalButton::Top),
            false
        ));
    }

    #[test]
    fn palm_in_higher_slot_never_overwrites_active_stylus() {
        let fb = monza_fb();
        let dev = monza_combined_elan_dev();
        let mut inp = KoboInput::from_devs(vec![], vec![]);
        let mut out = Vec::new();

        // Slot 0: active stylus with BTN_TOOL_PEN == 1 at (840, 632)
        // Slot 1: resting palm (TOOL_TYPE_FINGER) at (100, 100)
        for e in [
            ev(EV_KEY, BTN_TOOL_PEN, 1),
            ev(EV_ABS, ABS_MT_SLOT, 0),
            ev(EV_ABS, ABS_MT_TRACKING_ID, 7),
            ev(EV_ABS, ABS_MT_TOOL_TYPE, TOOL_TYPE_PEN),
            ev(EV_ABS, ABS_MT_POSITION_X, 840),
            ev(EV_ABS, ABS_MT_POSITION_Y, 632),
            ev(EV_ABS, ABS_MT_PRESSURE, 1800),
            ev(EV_ABS, ABS_MT_SLOT, 1),
            ev(EV_ABS, ABS_MT_TRACKING_ID, 8),
            ev(EV_ABS, ABS_MT_TOOL_TYPE, TOOL_TYPE_FINGER),
            ev(EV_ABS, ABS_MT_POSITION_X, 100),
            ev(EV_ABS, ABS_MT_POSITION_Y, 100),
            ev(EV_ABS, ABS_MT_PRESSURE, 0),
            ev(EV_SYN, SYN_REPORT, 0),
        ] {
            inp.process_raw_event(&dev, e, 1000, &fb, &mut out);
        }
        let expected_pen = map_sensor_to_screen(840, 632, dev.mt_x_min, dev.mt_x_max, dev.mt_y_min, dev.mt_y_max, &fb);
        match out.as_slice() {
            [KoboEvent::PenDown { x, y, .. }] => {
                assert!((*x - expected_pen.0).abs() < 1.0 && (*y - expected_pen.1).abs() < 1.0,
                    "pen teleported to ({}, {}) instead of ({}, {})", x, y, expected_pen.0, expected_pen.1);
            }
            other => panic!("expected PenDown at stylus slot, got {:?}", other),
        }
    }

    #[test]
    fn mt_protocol_b_repeat_tap_at_same_coords_emits_second_finger_down() {
        let fb = monza_fb();
        let dev = monza_combined_elan_dev();
        let mut inp = KoboInput::from_devs(vec![], vec![]);
        let mut out = Vec::new();

        // First tap at (1200, 600)
        for e in [
            ev(EV_ABS, ABS_MT_SLOT, 0),
            ev(EV_ABS, ABS_MT_TRACKING_ID, 1),
            ev(EV_ABS, ABS_MT_TOOL_TYPE, TOOL_TYPE_FINGER),
            ev(EV_ABS, ABS_MT_POSITION_X, 1200),
            ev(EV_ABS, ABS_MT_POSITION_Y, 600),
            ev(EV_SYN, SYN_REPORT, 0),
        ] {
            inp.process_raw_event(&dev, e, 100, &fb, &mut out);
        }
        let first = match out.as_slice() {
            [KoboEvent::FingerDown { x, y }] => (*x, *y),
            other => panic!("expected first FingerDown, got {:?}", other),
        };
        out.clear();

        // Lift
        for e in [ev(EV_ABS, ABS_MT_TRACKING_ID, -1), ev(EV_SYN, SYN_REPORT, 0)] {
            inp.process_raw_event(&dev, e, 150, &fb, &mut out);
        }
        assert_eq!(out, vec![KoboEvent::FingerUp]);
        out.clear();

        // Second tap at EXACT same coords — kernel omits ABS_MT_POSITION_X / Y
        for e in [
            ev(EV_ABS, ABS_MT_TRACKING_ID, 2),
            ev(EV_ABS, ABS_MT_TOOL_TYPE, TOOL_TYPE_FINGER),
            ev(EV_SYN, SYN_REPORT, 0),
        ] {
            inp.process_raw_event(&dev, e, 250, &fb, &mut out);
        }
        match out.as_slice() {
            [KoboEvent::FingerDown { x, y }] => {
                assert!((*x - first.0).abs() < 0.5 && (*y - first.1).abs() < 0.5);
            }
            other => panic!("expected second FingerDown at persistent coords, got {:?}", other),
        }
    }
}
