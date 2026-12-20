use serde::{Deserialize, Serialize};
use std::path::Path;

/// Live hardware frontlight brightness & ComfortLight PRO warmth (`0..=100%`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrontlightState {
    pub brightness: u8,
    pub warmth: u8,
    pub has_warmth: bool,
}

impl Default for FrontlightState {
    fn default() -> Self {
        Self {
            brightness: 25,
            warmth: 0,
            has_warmth: true,
        }
    }
}

/// Simple 24-bit RGB color for native Kaleido 3 E-Ink and desktop rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const BLACK: Self = Self(0, 0, 0);
    pub const WHITE: Self = Self(255, 255, 255);

    #[inline]
    pub fn adjust_brightness(self, delta: i32) -> Self {
        Self(
            (self.0 as i32 + delta).clamp(0, 255) as u8,
            (self.1 as i32 + delta).clamp(0, 255) as u8,
            (self.2 as i32 + delta).clamp(0, 255) as u8,
        )
    }
}

/// Semantic color palette calibrated for Kobo Libra Colour (E-Ink Kaleido 3).
/// Text, gridlines, and solved puzzle squares ALWAYS remain pure 300 PPI black on pure white.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePalette {
    /// Pure white page canvas (`#FFFFFF`) for maximum Kaleido 3 reflectivity.
    pub paper: Rgb,
    /// Pure 300 PPI carbon black (`#000000`) for clues, gridlines, borders, and solved squares.
    pub ink: Rgb,
    /// Secondary labels & metadata.
    pub muted: Rgb,
    /// Hairline 1 px internal dividers.
    pub light_rule: Rgb,
    /// Quiet tint for 5-block clue shading & collapsed filter summary strips.
    pub zebra: Rgb,
    /// Freehand pencil notes.
    pub graphite: Rgb,
    /// Uniform `×` mark ink.
    pub cross: Rgb,
    /// Active structural selection fill (tabs, segmented controls, active folder rows).
    pub seg_active: Rgb,
    /// Accent color (ON toggles, SOLVED/PIN stamps, primary buttons, hover ticks).
    pub accent: Rgb,
    /// Subtle accent-side text for muted captions inside dark/colored blocks.
    pub on_dark_muted: Rgb,
    /// Pencil Trial mode strokes, hatch lines, and `TRIAL` pill (red checking pencil / drafting lead).
    pub trial: Rgb,
    /// Light background tint inside hatched Pencil Trial squares.
    pub trial_fill: Rgb,
    /// Destructive confirmation & misplaced answer-key banner ink.
    pub alert: Rgb,
}

/// Color palettes calibrated for Kobo Libra Colour (E-Ink Kaleido 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorTheme {
    /// Black & white with matte vermilion accents and light gray clue bands.
    SignalVermilion,
    /// Japanese architectural draftsman: Prussian indigo controls + non-photo blue trial lead.
    BlueprintIndigo,
    /// Two-color risograph print zine: matte pine green chrome + warm terracotta trial pencil.
    RisographPine,
    /// Japanese stationery print: sumi espresso structure + vermilion hanko stamps + warm stone bands.
    HankoWashi,
    /// Pure 300 PPI monochrome black & white (zero color filter tint).
    PureInk,
}

impl ColorTheme {
    pub const ALL: [Self; 5] = [
        Self::SignalVermilion,
        Self::BlueprintIndigo,
        Self::RisographPine,
        Self::HankoWashi,
        Self::PureInk,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::SignalVermilion => "Vermilion",
            Self::BlueprintIndigo => "Blueprint",
            Self::RisographPine => "Risograph",
            Self::HankoWashi => "Hanko",
            Self::PureInk => "Pure Ink",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::SignalVermilion => "Black & white with matte vermilion accents and red trial pencil",
            Self::BlueprintIndigo => "Indigo controls, light blue clue bands & blue trial pencil",
            Self::RisographPine => "Matte pine green accents & warm terracotta trial pencil",
            Self::HankoWashi => "Dark ink controls, vermilion accents & warm beige clue bands",
            Self::PureInk => "Pure black & white with no color accents",
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&t| t == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn palette(self) -> ThemePalette {
        match self {
            Self::SignalVermilion => ThemePalette {
                paper: Rgb::WHITE,
                ink: Rgb::BLACK,
                muted: Rgb(76, 82, 90),
                light_rule: Rgb(118, 123, 130),
                zebra: Rgb(218, 224, 230),
                graphite: Rgb(44, 48, 54),
                cross: Rgb::BLACK,
                seg_active: Rgb(24, 27, 32),
                accent: Rgb(198, 61, 43),
                on_dark_muted: Rgb(206, 210, 214),
                trial: Rgb(198, 61, 43),
                trial_fill: Rgb(249, 228, 224),
                alert: Rgb(186, 45, 32),
            },
            Self::BlueprintIndigo => ThemePalette {
                paper: Rgb::WHITE,
                ink: Rgb::BLACK,
                muted: Rgb(68, 84, 102),
                light_rule: Rgb(112, 126, 142),
                zebra: Rgb(214, 226, 238),
                graphite: Rgb(42, 52, 64),
                cross: Rgb::BLACK,
                seg_active: Rgb(29, 74, 117),
                accent: Rgb(29, 74, 117),
                on_dark_muted: Rgb(198, 214, 229),
                trial: Rgb(39, 104, 168),
                trial_fill: Rgb(222, 234, 248),
                alert: Rgb(184, 58, 45),
            },
            Self::RisographPine => ThemePalette {
                paper: Rgb::WHITE,
                ink: Rgb::BLACK,
                muted: Rgb(68, 84, 76),
                light_rule: Rgb(114, 128, 120),
                zebra: Rgb(216, 228, 221),
                graphite: Rgb(44, 52, 48),
                cross: Rgb::BLACK,
                seg_active: Rgb(34, 84, 66),
                accent: Rgb(34, 84, 66),
                on_dark_muted: Rgb(196, 216, 207),
                trial: Rgb(196, 104, 40),
                trial_fill: Rgb(246, 230, 216),
                alert: Rgb(184, 66, 40),
            },
            Self::HankoWashi => ThemePalette {
                paper: Rgb::WHITE,
                ink: Rgb::BLACK,
                muted: Rgb(84, 78, 68),
                light_rule: Rgb(126, 118, 106),
                zebra: Rgb(226, 220, 208),
                graphite: Rgb(48, 44, 40),
                cross: Rgb::BLACK,
                seg_active: Rgb(38, 34, 30),
                accent: Rgb(181, 48, 36),
                on_dark_muted: Rgb(214, 208, 198),
                trial: Rgb(181, 48, 36),
                trial_fill: Rgb(246, 224, 222),
                alert: Rgb(181, 48, 36),
            },
            Self::PureInk => ThemePalette {
                paper: Rgb::WHITE,
                ink: Rgb::BLACK,
                muted: Rgb(82, 82, 82),
                light_rule: Rgb(120, 120, 120),
                zebra: Rgb(222, 222, 222),
                graphite: Rgb(44, 44, 44),
                cross: Rgb::BLACK,
                seg_active: Rgb::BLACK,
                accent: Rgb::BLACK,
                on_dark_muted: Rgb(194, 194, 194),
                trial: Rgb(52, 52, 52),
                trial_fill: Rgb(214, 214, 214),
                alert: Rgb::BLACK,
            },
        }
    }
}

/// Three layout styles for the library and puzzle views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DesignStyle {
    /// Native Kobo UI (compact top bar, 2-column library grid).
    Instrument,
    /// Conceptis / Obrazki Logiczne print sheet (zero top navbar, full-page grid, bottom folio).
    Paperback,
    /// Compact pocket-book layout (double frame, bold inverted badges).
    Pocket,
}

impl DesignStyle {
    pub const ALL: [Self; 3] = [Self::Instrument, Self::Paperback, Self::Pocket];

    pub fn label(self) -> &'static str {
        match self {
            Self::Instrument => "Instrument",
            Self::Paperback => "Paperback",
            Self::Pocket => "Pocket",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Instrument => "Compact top bar, 2-col portrait / 4-col landscape library",
            Self::Paperback => "No top bar, puzzle # in corner, bottom footer, dense index",
            Self::Pocket => "Bold inverted badges, double outer frame",
        }
    }
}

/// Physical stylus hardware model so reversed MPP evdev codes (Metapen M2 vs Kobo Stylus 2)
/// are normalized cleanly into logical "Thumb Button" and "Back / Tail" actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PenHardware {
    KoboStylus2,
    MetapenM2,
}

impl PenHardware {
    pub const ALL: [Self; 2] = [Self::KoboStylus2, Self::MetapenM2];

    pub fn label(self) -> &'static str {
        match self {
            Self::KoboStylus2 => "Kobo Stylus 2",
            Self::MetapenM2 => "Metapen M2",
        }
    }
}

/// Action bound to a stylus auxiliary input (thumb button or flat back/tail end).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StylusAction {
    Erase,
    FillBlack,
    PencilOnly,
    MarkCross,
    Disabled,
}

impl StylusAction {
    pub const ALL: [Self; 5] = [
        Self::Erase,
        Self::FillBlack,
        Self::PencilOnly,
        Self::MarkCross,
        Self::Disabled,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Erase => "Erase",
            Self::FillBlack => "Fill Black",
            Self::PencilOnly => "Raw Pencil",
            Self::MarkCross => "Mark X",
            Self::Disabled => "Off",
        }
    }
}

/// Action bound to a physical Kobo page-turn button tap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ButtonTapAction {
    Undo,
    Redo,
    ResetZoom,
    ToggleTrial,
    Disabled,
}

impl ButtonTapAction {
    pub const ALL: [Self; 5] = [
        Self::Undo,
        Self::Redo,
        Self::ResetZoom,
        Self::ToggleTrial,
        Self::Disabled,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::ResetZoom => "Reset Zoom",
            Self::ToggleTrial => "Trial",
            Self::Disabled => "Off",
        }
    }
}

/// Momentary action active only while a physical page-turn button is held down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ButtonHoldAction {
    RawPencilLock,
    LeanBackPeek,
    HideNotesPeek,
    EraseHold,
    Disabled,
}

impl ButtonHoldAction {
    pub const ALL: [Self; 5] = [
        Self::RawPencilLock,
        Self::LeanBackPeek,
        Self::HideNotesPeek,
        Self::EraseHold,
        Self::Disabled,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::RawPencilLock => "Raw Pencil",
            Self::LeanBackPeek => "Full Peek",
            Self::HideNotesPeek => "Hide Notes",
            Self::EraseHold => "Erase",
            Self::Disabled => "Off",
        }
    }
}

/// Action bound to a quick double-tap of a physical Kobo page-turn button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ButtonDoubleTapAction {
    ResetZoom,
    RefreshScreen,
    ToggleTrial,
    CheckAnswerKey,
    BrushNotes,
    Disabled,
}

impl ButtonDoubleTapAction {
    pub const ALL: [Self; 6] = [
        Self::ResetZoom,
        Self::RefreshScreen,
        Self::ToggleTrial,
        Self::CheckAnswerKey,
        Self::BrushNotes,
        Self::Disabled,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ResetZoom => "Reset Zoom",
            Self::RefreshScreen => "Refresh",
            Self::ToggleTrial => "Trial",
            Self::CheckAnswerKey => "Check Key",
            Self::BrushNotes => "Clear Notes",
            Self::Disabled => "Off",
        }
    }
}

/// How frequently Sumi runs a flashing Kaleido 3 full-clean refresh while solving.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RefreshCadence {
    Manual,
    Every10,
    Every4,
    EveryMove,
}

impl RefreshCadence {
    pub const ALL: [Self; 4] = [Self::Manual, Self::Every10, Self::Every4, Self::EveryMove];

    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => "Scene Changes",
            Self::Every10 => "Every 10",
            Self::Every4 => "Every 4",
            Self::EveryMove => "Every Move",
        }
    }

    pub fn interval(self) -> Option<u32> {
        match self {
            Self::Manual => None,
            Self::Every10 => Some(10),
            Self::Every4 => Some(4),
            Self::EveryMove => Some(1),
        }
    }
}

pub const MIN_NIB_MM: f32 = 0.10;
pub const MAX_NIB_MM: f32 = 1.00;
pub const DEFAULT_NIB_MM: f32 = 0.25;

pub const MIN_FILL_PERCENT: u8 = 5;
pub const MAX_FILL_PERCENT: u8 = 100;
pub const DEFAULT_FILL_PERCENT: u8 = 50;

/// Legacy 3-step mechanical-pencil width enum (retained for backwards-compatible JSON loading).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NibWidth {
    Hairline01,
    Fine02,
    Medium03,
}

impl NibWidth {
    pub const ALL: [Self; 3] = [Self::Hairline01, Self::Fine02, Self::Medium03];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hairline01 => "Fine (0.2)",
            Self::Fine02 => "Medium (0.3)",
            Self::Medium03 => "Bold (0.5)",
        }
    }

    pub fn base_px(self) -> f32 {
        match self {
            Self::Hairline01 => 2.5,
            Self::Fine02 => 3.6,
            Self::Medium03 => 5.0,
        }
    }
}

/// What remains visible on the E-Ink screen while the Kobo Libra Colour is asleep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SleepScreen {
    /// Per-puzzle clue-barcode & progress poster (or full artwork when solved).
    PuzzlePoster,
    /// Keep your active puzzle sheet frozen right as you left it with a bottom SLEEPING pill.
    CurrentPuzzle,
    /// Clean pure-white minimalist 5×5 emblem cover sheet.
    Cover,
}

impl SleepScreen {
    pub const ALL: [Self; 3] = [Self::PuzzlePoster, Self::CurrentPuzzle, Self::Cover];

    pub fn label(self) -> &'static str {
        match self {
            Self::PuzzlePoster => "Unique Puzzle Art",
            Self::CurrentPuzzle => "Frozen Sheet",
            Self::Cover => "Minimal Cover",
        }
    }
}

/// Solve timer readout mode on the puzzle screen (exact time is always tracked under the hood).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimerMode {
    /// Hide timer on the puzzle sheet (exact time still appears on Solved / Info / Statistics).
    Off,
    /// Quiet once-per-minute readout (`0m`, `1m`, `12m`) with zero per-second updates.
    QuietMinutes,
    /// Live continuous `MM:SS` readout (`00:01`, `00:02`...) with zero-flash partial E-Ink updates;
    /// automatically pauses after 90 s of inactivity so battery stays protected when idle.
    LiveSeconds,
}

/// How long the Kobo may sit untouched with Sumi open before it suspends by itself
/// (Nickel normally does this; without it the frontlight and SoC stay on indefinitely).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutoSleep {
    Off,
    Min5,
    Min10,
    Min15,
    Min30,
}

impl AutoSleep {
    pub const ALL: [Self; 5] = [Self::Off, Self::Min5, Self::Min10, Self::Min15, Self::Min30];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Never",
            Self::Min5 => "5 min",
            Self::Min10 => "10 min",
            Self::Min15 => "15 min",
            Self::Min30 => "30 min",
        }
    }

    /// Idle threshold in milliseconds (`None` = never auto-sleep).
    pub fn idle_ms(self) -> Option<u64> {
        let mins = match self {
            Self::Off => return None,
            Self::Min5 => 5,
            Self::Min10 => 10,
            Self::Min15 => 15,
            Self::Min30 => 30,
        };
        Some(mins * 60_000)
    }
}

impl TimerMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::QuietMinutes, Self::LiveSeconds];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::QuietMinutes => "Minutes (1m)",
            Self::LiveSeconds => "Live (00:00)",
        }
    }
}

/// Wall-clock readout mode on the puzzle screen (updates quietly once per minute on E-Ink).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClockMode {
    Off,
    H24,
    H12,
}

impl ClockMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::H24, Self::H12];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::H24 => "24h",
            Self::H12 => "12h",
        }
    }
}

/// Hardware auto-rotation policy across all 4 Kobo Libra Colour orientations (UR / CW / UD / CCW).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RotationMode {
    /// Automatically follow all 4 orientations (Portrait & Landscape, left- or right-hand hold).
    AutoAll4,
    /// Automatically flip 180° between Portrait Upright (UR) and Portrait Inverted (UD).
    PortraitOnly,
    /// Automatically flip 180° between Landscape Right (CW) and Landscape Left (CCW).
    LandscapeOnly,
    /// Keep current orientation locked; ignore G-sensor switches.
    Locked,
}

impl RotationMode {
    pub const ALL: [Self; 4] = [
        Self::AutoAll4,
        Self::PortraitOnly,
        Self::LandscapeOnly,
        Self::Locked,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::AutoAll4 => "Auto (All 4)",
            Self::PortraitOnly => "Portrait",
            Self::LandscapeOnly => "Landscape",
            Self::Locked => "Locked",
        }
    }

    pub fn allows(self, ori: crate::layout::Orientation) -> bool {
        match self {
            Self::AutoAll4 => true,
            Self::PortraitOnly => ori.is_portrait(),
            Self::LandscapeOnly => ori.is_landscape(),
            Self::Locked => false,
        }
    }
}

/// Complete user-configurable preferences, persisted as JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    // --- Look ---
    pub design_style: DesignStyle,
    pub color_theme: ColorTheme,
    pub sleep_screen: SleepScreen,
    pub refresh_cadence: RefreshCadence,
    pub clue_zebra_bands: bool,
    pub border_index_ticks: bool,
    pub hover_margin_ticks: bool,
    pub drag_length_counter: bool,
    pub mini_preview_corner: bool,
    pub resume_last_puzzle: bool,
    /// Wall clock display format (`Off`, `24h`, `12h`) in the quiet puzzle chrome strip.
    pub clock_mode: ClockMode,
    /// Solve timer display format (`Off`, `Minutes (1m)`, `Live (00:00)`).
    pub timer_mode: TimerMode,
    /// Legacy boolean kept in sync with `timer_mode` for backwards compatibility.
    pub show_timer: bool,
    /// Show minimal battery level indicator in Library and Puzzle bars.
    pub show_battery: bool,
    /// Suspend automatically after this long without any touch, pen, or button input.
    pub auto_sleep: AutoSleep,
    /// Allow magnetic SleepCover hall sensor to automatically sleep and wake the Kobo.
    pub sleep_cover_enabled: bool,
    /// Allow vertical single-finger swipe along the left edge to adjust frontlight brightness.
    pub edge_frontlight_swipe: bool,

    // --- Pen & Recognition ---
    pub pen_hardware: PenHardware,
    /// Action when holding the physical thumb/side button on the pen.
    pub thumb_action: StylusAction,
    /// Action when flipping the pen to its flat back/tail end.
    pub tail_action: StylusAction,
    pub nib_width: NibWidth,
    /// Continuous pencil boldness in millimeters (`0.10` – `1.00 mm`).
    pub nib_boldness_mm: f32,
    pub pressure_sensitivity: bool,
    /// Draw a straight line through square(s) and back to fill them solid black.
    pub auto_fill_line_back: bool,
    /// Manually color a square past `fill_percent` (`5%–100%`) to snap it solid black.
    pub auto_fill_shaded: bool,
    /// Target percentage (`5` – `100%`) of a square's interior shaded before snapping solid black.
    pub fill_percent: u8,
    pub live_trailing_fill: bool,
    pub auto_x_line_enabled: bool,
    pub auto_x_single_enabled: bool,

    // --- Physical Buttons & Grip ---
    pub top_button_tap: ButtonTapAction,
    pub top_button_double_tap: ButtonDoubleTapAction,
    pub top_button_hold: ButtonHoldAction,
    pub bottom_button_tap: ButtonTapAction,
    pub bottom_button_double_tap: ButtonDoubleTapAction,
    pub bottom_button_hold: ButtonHoldAction,
    pub rotation_mode: RotationMode,
    /// Legacy alias kept in sync with `rotation_mode` for backwards-compatible JSON loading.
    pub auto_rotate_180: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            // Look: Instrument layout + Signal Vermilion palette by default.
            design_style: DesignStyle::Instrument,
            color_theme: ColorTheme::SignalVermilion,
            sleep_screen: SleepScreen::PuzzlePoster,
            refresh_cadence: RefreshCadence::Manual,
            clue_zebra_bands: true,
            border_index_ticks: true,
            hover_margin_ticks: true,
            drag_length_counter: false,
            mini_preview_corner: true,
            resume_last_puzzle: false,
            clock_mode: ClockMode::H24,
            timer_mode: TimerMode::LiveSeconds,
            show_timer: true,
            show_battery: true,
            auto_sleep: AutoSleep::Min10,
            sleep_cover_enabled: true,
            edge_frontlight_swipe: false,

            // Pen: Thumb = Erase, Wide Back/Tail = Broad Black Fill Marker, Tip = Fine Smart Pencil.
            pen_hardware: PenHardware::KoboStylus2,
            thumb_action: StylusAction::Erase,
            tail_action: StylusAction::FillBlack,
            nib_width: NibWidth::Hairline01,
            nib_boldness_mm: DEFAULT_NIB_MM,
            pressure_sensitivity: true,
            auto_fill_line_back: true,
            auto_fill_shaded: true,
            fill_percent: DEFAULT_FILL_PERCENT,
            live_trailing_fill: true,
            auto_x_line_enabled: true,
            auto_x_single_enabled: true,

            // Physical Buttons:
            // Top:    Tap = Undo | Double-Tap = Refresh E-Ink | Hold = Raw Pencil
            // Bottom: Tap = Redo | Double-Tap = Reset Zoom    | Hold = Full Peek (same button!)
            top_button_tap: ButtonTapAction::Undo,
            top_button_double_tap: ButtonDoubleTapAction::RefreshScreen,
            top_button_hold: ButtonHoldAction::RawPencilLock,
            bottom_button_tap: ButtonTapAction::Redo,
            bottom_button_double_tap: ButtonDoubleTapAction::ResetZoom,
            bottom_button_hold: ButtonHoldAction::LeanBackPeek,
            rotation_mode: RotationMode::AutoAll4,
            auto_rotate_180: true,
        }
    }
}

impl Preferences {
    pub fn reset_to_defaults(&mut self) {
        *self = Self::default();
    }

    pub fn reset_pen_defaults(&mut self) {
        let d = Self::default();
        self.pen_hardware = d.pen_hardware;
        self.thumb_action = d.thumb_action;
        self.tail_action = d.tail_action;
        self.nib_width = d.nib_width;
        self.nib_boldness_mm = d.nib_boldness_mm;
        self.pressure_sensitivity = d.pressure_sensitivity;
        self.auto_fill_line_back = d.auto_fill_line_back;
        self.auto_fill_shaded = d.auto_fill_shaded;
        self.fill_percent = d.fill_percent;
        self.live_trailing_fill = d.live_trailing_fill;
        self.auto_x_line_enabled = d.auto_x_line_enabled;
        self.auto_x_single_enabled = d.auto_x_single_enabled;
    }

    pub fn reset_grid_defaults(&mut self) {
        let d = Self::default();
        self.clue_zebra_bands = d.clue_zebra_bands;
        self.border_index_ticks = d.border_index_ticks;
        self.hover_margin_ticks = d.hover_margin_ticks;
        self.drag_length_counter = d.drag_length_counter;
        self.mini_preview_corner = d.mini_preview_corner;
        self.resume_last_puzzle = d.resume_last_puzzle;
        self.clock_mode = d.clock_mode;
        self.timer_mode = d.timer_mode;
        self.show_timer = d.show_timer;
        self.show_battery = d.show_battery;
        self.auto_sleep = d.auto_sleep;
        self.refresh_cadence = d.refresh_cadence;
        self.sleep_screen = d.sleep_screen;
    }

    pub fn reset_buttons_defaults(&mut self) {
        let d = Self::default();
        self.top_button_tap = d.top_button_tap;
        self.top_button_double_tap = d.top_button_double_tap;
        self.top_button_hold = d.top_button_hold;
        self.bottom_button_tap = d.bottom_button_tap;
        self.bottom_button_double_tap = d.bottom_button_double_tap;
        self.bottom_button_hold = d.bottom_button_hold;
        self.rotation_mode = d.rotation_mode;
        self.auto_rotate_180 = d.auto_rotate_180;
        self.sleep_cover_enabled = d.sleep_cover_enabled;
        self.edge_frontlight_swipe = d.edge_frontlight_swipe;
    }

    pub fn reset_style_defaults(&mut self) {
        let d = Self::default();
        self.design_style = d.design_style;
        self.color_theme = d.color_theme;
    }

    pub fn set_nib_boldness_mm(&mut self, mm: f32) {
        let clamped = mm.clamp(MIN_NIB_MM, MAX_NIB_MM);
        self.nib_boldness_mm = (clamped * 100.0).round() / 100.0;
        self.nib_width = if self.nib_boldness_mm <= 0.25 {
            NibWidth::Hairline01
        } else if self.nib_boldness_mm <= 0.42 {
            NibWidth::Fine02
        } else {
            NibWidth::Medium03
        };
    }

    /// Maps pencil boldness (`0.10` – `1.00 mm`) cleanly to 300 PPI pixel stroke width (`1.8` – `9.0 px`).
    pub fn nib_base_px(&self) -> f32 {
        let mm = self.nib_boldness_mm.clamp(MIN_NIB_MM, MAX_NIB_MM);
        1.0 + mm * 8.0
    }

    pub fn any_auto_fill_enabled(&self) -> bool {
        self.auto_fill_line_back || self.auto_fill_shaded
    }

    pub fn set_fill_percent(&mut self, pct: u8) {
        self.fill_percent = pct.clamp(MIN_FILL_PERCENT, MAX_FILL_PERCENT);
    }

    pub fn fill_percent_fraction(&self) -> f32 {
        self.fill_percent.clamp(MIN_FILL_PERCENT, MAX_FILL_PERCENT) as f32 / 100.0
    }

    /// Resolves raw MPP evdev flags (`raw_barrel` = `BTN_STYLUS`, `raw_tail` = `BTN_STYLUS2`)
    /// into the configured logical action, normalizing Metapen M2's reversed codes.
    pub fn resolve_stylus_action(&self, raw_barrel: bool, raw_tail: bool) -> Option<StylusAction> {
        let (is_thumb, is_tail) = match self.pen_hardware {
            PenHardware::KoboStylus2 => (raw_barrel, raw_tail),
            PenHardware::MetapenM2 => (raw_tail, raw_barrel),
        };
        if is_tail {
            Some(self.tail_action)
        } else if is_thumb {
            Some(self.thumb_action)
        } else {
            None
        }
    }

    pub fn load_or_default(path: &Path) -> Self {
        let Some((mut prefs, raw)) = crate::load_json_with_backup::<Self>(path) else {
            return Self::default();
        };
        if !raw.contains("\"timer_mode\"") && !prefs.show_timer {
            prefs.timer_mode = TimerMode::Off;
        }
        if !raw.contains("\"auto_fill_line_back\"") {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                if val.get("auto_fill_enabled").and_then(|v| v.as_bool()) == Some(false) {
                    prefs.auto_fill_line_back = false;
                    prefs.auto_fill_shaded = false;
                }
            }
        }
        prefs.show_timer = prefs.timer_mode != TimerMode::Off;
        prefs
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        crate::write_atomic_with_backup(path, json.as_bytes(), true)
    }
}
