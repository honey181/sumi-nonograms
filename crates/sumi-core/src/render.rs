use crate::gesture::ActiveGesture;
use crate::history::PuzzleDoc;
use crate::layout::{PixelRect, PuzzleLayout, ScreenSize, Viewport, PAGE_H, PAGE_W};
use crate::library::{LibraryMeta, LocalSortOrder, LocalStatusFilter};
use crate::online::{
    BrowseQuery, CatalogEntry, DifficultyFilter, HanjieSort, HanjieTag, NonDbCollection, NonDbSort,
    OnlineSource, QualityFilter, SizeFilter, SortOrder,
};
use crate::prefs::{
    AutoSleep, ButtonDoubleTapAction, ButtonHoldAction, ButtonTapAction, ClockMode, ColorTheme,
    DesignStyle, FrontlightState, PenHardware, Preferences,
    RefreshCadence, Rgb, RotationMode, SleepScreen, StylusAction, ThemePalette, TimerMode,
    MAX_FILL_PERCENT, MAX_NIB_MM, MIN_FILL_PERCENT, MIN_NIB_MM,
};
use crate::stats::BatteryStatus;
use crate::puzzle::{CellState, Puzzle};
use crate::stats::{format_duration_exact, format_duration_quiet};
use crate::stroke::{Stroke, StrokePoint};
use fontdue::{Font, FontSettings};
use std::collections::HashMap;

const FONT_REG: &[u8] = include_bytes!("../assets/fonts/Barlow-Regular.ttf");
const FONT_MED: &[u8] = include_bytes!("../assets/fonts/Barlow-Medium.ttf");
const FONT_SEMI: &[u8] = include_bytes!("../assets/fonts/Barlow-SemiBold.ttf");
const FONT_BOLD: &[u8] = include_bytes!("../assets/fonts/Barlow-Bold.ttf");
const FONT_COND_SEMI: &[u8] = include_bytes!("../assets/fonts/BarlowCondensed-SemiBold.ttf");
const FONT_COND_BOLD: &[u8] = include_bytes!("../assets/fonts/BarlowCondensed-Bold.ttf");

/// Core 300 PPI monochrome extremes (all themed colors come from `Renderer::theme`).
pub const INK_WHITE: Rgb = Rgb::WHITE;
pub const INK_BLACK: Rgb = Rgb::BLACK;

/// Hardware waveform refresh hint consumed by the Kobo FBInk backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshKind {
    FastMono,
    CleanPartial,
    FullClean,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefreshRequest {
    pub rect: PixelRect,
    /// Optional second disjoint dirty rectangle (e.g., top+left hover border strips or
    /// filled cell + top-left miniature preview) so we never blit a giant bounding box
    /// across untouched Kaleido 3 puzzle cells!
    pub extra_rect: Option<PixelRect>,
    pub kind: RefreshKind,
}

impl RefreshRequest {
    pub fn new(rect: PixelRect, kind: RefreshKind) -> Self {
        Self {
            rect,
            extra_rect: None,
            kind,
        }
    }

    pub fn with_extra(rect: PixelRect, extra: Option<PixelRect>, kind: RefreshKind) -> Self {
        let extra_rect = extra.filter(|e| !e.is_empty());
        Self {
            rect,
            extra_rect,
            kind,
        }
    }

    /// Merges two refresh requests while keeping up to two disjoint rectangles separated
    /// whenever unioning them would bloat the refreshed E-Ink area by > 2×.
    pub fn merge(self, other: Self, bounds: ScreenSize) -> Self {
        let kind = match (self.kind, other.kind) {
            (RefreshKind::FullClean, _) | (_, RefreshKind::FullClean) => RefreshKind::FullClean,
            (RefreshKind::CleanPartial, _) | (_, RefreshKind::CleanPartial) => {
                RefreshKind::CleanPartial
            }
            _ => RefreshKind::FastMono,
        };
        if kind == RefreshKind::FullClean {
            return Self::new(bounds.full_rect(), RefreshKind::FullClean);
        }
        let mut r1 = self.rect.clamp_to(bounds);
        let mut r2 = self
            .extra_rect
            .map(|r| r.clamp_to(bounds))
            .filter(|r| !r.is_empty());
        for cand in [Some(other.rect), other.extra_rect].into_iter().flatten() {
            let c = cand.clamp_to(bounds);
            if c.is_empty() {
                continue;
            }
            if r1.is_empty() {
                r1 = c;
            } else if r2.is_none() {
                let merged = r1.union(c);
                let sum_area = (r1.width() as i64 * r1.height() as i64)
                    + (c.width() as i64 * c.height() as i64);
                let union_area = merged.width() as i64 * merged.height() as i64;
                if union_area > sum_area * 2 {
                    r2 = Some(c);
                } else {
                    r1 = merged;
                }
            } else if let Some(e2) = r2 {
                let u1 = r1.union(c);
                let u2 = e2.union(c);
                let d1 = (u1.width() as i64 * u1.height() as i64)
                    - (r1.width() as i64 * r1.height() as i64);
                let d2 = (u2.width() as i64 * u2.height() as i64)
                    - (e2.width() as i64 * e2.height() as i64);
                if d1 <= d2 {
                    r1 = u1;
                } else {
                    r2 = Some(u2);
                }
            }
        }
        Self {
            rect: r1,
            extra_rect: r2,
            kind,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontFace {
    Regular,
    Medium,
    SemiBold,
    Bold,
    CondSemiBold,
    CondBold,
}

#[derive(Clone)]
struct CachedGlyph {
    metrics: fontdue::Metrics,
    bitmap: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HitRegion<T> {
    pub rect: PixelRect,
    pub id: T,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    BackToIndex,
    PuzzleInfo,
    TogglePin,
    MoveToFolder,
    ToggleTrial,
    CommitTrial,
    DiscardTrial,
    BrushPencilNotes,
    CheckAnswerKey,
    RefreshScreen,
    ResetZoom,
    OpenFrontlight,
    OpenPreferences,
    ClearPage,
    RemovePuzzle,
    ExitToKobo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightSliderTarget {
    Brightness,
    Warmth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightModalClick {
    Close,
    BrightnessStep(i32),
    BrightnessTrack(i32, i32),
    BrightnessOff,
    WarmthStep(i32),
    WarmthTrack(i32, i32),
    SleepNow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefsTab {
    Pen,
    Grid,
    Buttons,
    Style,
}

impl PrefsTab {
    pub const ALL: [Self; 4] = [Self::Pen, Self::Grid, Self::Buttons, Self::Style];

    pub fn label(self) -> &'static str {
        match self {
            Self::Pen => "Pen",
            Self::Grid => "Grid",
            Self::Buttons => "Buttons",
            Self::Style => "Style",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliderTarget {
    PencilBoldness,
    FillPercent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefKeypad {
    pub target: SliderTarget,
    pub text: String,
    pub fresh: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SettingsResetModal {
    pub confirm_all_settings: bool,
    pub confirm_factory: bool,
    pub wipe_history: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefClick {
    Back,
    ResetDefaults,
    SwitchTab(PrefsTab),
    SetStyle(DesignStyle),
    SetColorTheme(ColorTheme),
    SetPenHardware(PenHardware),
    SetThumbAction(StylusAction),
    SetTailAction(StylusAction),
    SliderStep(SliderTarget, i32),
    SliderTrack(SliderTarget, i32, i32),
    OpenKeypad(SliderTarget),
    KeypadChar(char),
    KeypadBackspace,
    KeypadClear,
    KeypadCancel,
    KeypadApply,
    TogglePressure,
    ToggleAutoFillLineBack,
    ToggleAutoFillShaded,
    ToggleLiveTrailing,
    ToggleAutoXLine,
    ToggleAutoXSingle,
    ToggleZebraBands,
    ToggleBorderTicks,
    ToggleHoverTicks,
    ToggleDragCounter,
    ToggleMiniPreview,
    ToggleResumeLast,
    SetClockMode(ClockMode),
    SetTimerMode(TimerMode),
    ToggleShowBattery,
    SetAutoSleep(AutoSleep),
    SetRefreshCadence(RefreshCadence),
    SetSleepScreen(SleepScreen),
    OpenStats,
    ClearSolvedHistory,
    RestoreBuiltins,
    SetTopTap(ButtonTapAction),
    SetTopDoubleTap(ButtonDoubleTapAction),
    SetTopHold(ButtonHoldAction),
    SetBottomTap(ButtonTapAction),
    SetBottomDoubleTap(ButtonDoubleTapAction),
    SetBottomHold(ButtonHoldAction),
    SetRotationMode(RotationMode),
    ToggleSleepCover,
    ToggleEdgeFrontlight,
    ResetTabDefaults,
    ResetAllDefaults,
    ToggleFactoryWipeHistory,
    FactoryResetApp,
    CloseResetModal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyboardLayer {
    #[default]
    Lower,
    Upper,
    Symbols,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexClick {
    OpenPuzzle(usize),
    OpenFolder(String),
    ExitFolder,
    OpenFrontlight,
    OpenSettings,
    OpenOnline,
    OpenFolders,
    OpenStats,
    ExitToKobo,
    ToggleManage,
    ToggleLocalFilters,
    FocusLocalSearch,
    ClearLocalSearch,
    LocalKeyChar(char),
    LocalKeyBackspace,
    LocalKeyToggleShift,
    LocalKeyHide,
    SetLocalStatus(LocalStatusFilter),
    SetLocalSize(SizeFilter),
    SetLocalQuality(QualityFilter),
    SetLocalDifficulty(DifficultyFilter),
    SetLocalSort(LocalSortOrder),
    ResetLocalFilters,
    ApplyLocalFilters,
    PrevPage,
    NextPage,
    // Manage / Multi-select / Move / Info / Solved modal actions
    ManageSelectAllPage,
    ManageOpenActions,
    ManageNewFolder,
    ManageDone,
    CloseModal,
    ModalOpen(usize),
    ModalPuzzleInfo(usize),
    ModalTogglePin(usize),
    ModalOpenFolderPicker(usize),
    ModalFolderPage(i32),
    ModalAssignFolder(usize, Option<String>),
    ModalResetSheet(usize),
    ModalRemovePuzzle(usize),
    ModalOpenFolder(String),
    ModalRenameFolder(String),
    ModalTogglePinFolder(String),
    ModalDeleteFolderKeep(String),
    ModalDeleteFolderAll(String),
    BulkPin(bool),
    BulkOpenFolderPicker,
    BulkAssignFolder(Option<String>),
    BulkResetSheets,
    BulkRemovePuzzles,
    SolvedBackToIndex,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FoldersClick {
    Back,
    SelectAll,
    SelectPinned,
    SelectUnsorted,
    SelectNamed(String),
    StartNewFolder,
    StartRenameFolder(String),
    DeleteFolder(String),
    PrevPage,
    NextPage,
    KeyChar(char),
    KeyBackspace,
    ToggleShift,
    ClearName,
    SubmitName,
    CancelName,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnlineClick {
    Back,
    SelectSource(OnlineSource),
    ToggleFilters,
    FocusSearch,
    ClearSearch,
    SubmitSearch,
    SetSize(SizeFilter),
    SetQuality(QualityFilter),
    SetDifficulty(DifficultyFilter),
    SetSort(SortOrder),
    SetHanjieTag(HanjieTag),
    SetHanjieSort(HanjieSort),
    SetNonDbCollection(NonDbCollection),
    SetNonDbSort(NonDbSort),
    ToggleLineLogic,
    ToggleSpoilerFree,
    CycleSolvedFilter,
    ResetFilters,
    ApplyFilters,
    PrevPage,
    NextPage,
    GetAllOnPage,
    GetPuzzle(usize),
    OpenDownloaded(usize),
    KeyChar(char),
    KeyBackspace,
    ToggleShift,
    ToggleSymbols,
    KeyHideKeyboard,
}

/// Pure CPU 24-bit RGB rasterizer calibrated for 1264 x 1680 Kobo Libra Colour (Kaleido 3).
pub struct Renderer {
    pub width: u32,
    pub height: u32,
    /// Packed RGB24 framebuffer (`width * height * 3` bytes, R-G-B per pixel).
    pub pixels: Vec<u8>,
    pub theme: ThemePalette,
    fonts: [Font; 6],
    glyph_cache: HashMap<(FontFace, u16, char), CachedGlyph>,
}

impl Renderer {
    pub fn new() -> Self {
        let settings = FontSettings {
            scale: 48.0,
            ..FontSettings::default()
        };
        let fonts = [
            Font::from_bytes(FONT_REG, settings).expect("Barlow Regular"),
            Font::from_bytes(FONT_MED, settings).expect("Barlow Medium"),
            Font::from_bytes(FONT_SEMI, settings).expect("Barlow SemiBold"),
            Font::from_bytes(FONT_BOLD, settings).expect("Barlow Bold"),
            Font::from_bytes(FONT_COND_SEMI, settings).expect("Barlow Condensed SemiBold"),
            Font::from_bytes(FONT_COND_BOLD, settings).expect("Barlow Condensed Bold"),
        ];
        Self {
            width: PAGE_W,
            height: PAGE_H,
            pixels: vec![255u8; (PAGE_W * PAGE_H * 3) as usize],
            theme: ColorTheme::SignalVermilion.palette(),
            fonts,
            glyph_cache: HashMap::with_capacity(512),
        }
    }

    pub fn set_theme(&mut self, color_theme: ColorTheme) {
        self.theme = color_theme.palette();
    }

    #[inline]
    pub fn screen_size(&self) -> ScreenSize {
        ScreenSize {
            w: self.width,
            h: self.height,
        }
    }

    #[inline]
    pub fn full_rect(&self) -> PixelRect {
        PixelRect::new(0, 0, self.width as i32, self.height as i32)
    }

    #[inline]
    pub fn is_landscape(&self) -> bool {
        self.width > self.height
    }

    /// Resizes the renderer cleanly between Portrait (`1264 × 1680`) and Landscape (`1680 × 1264`).
    /// Because both have identical pixel count (`2,123,520`), rotating 90° does zero heap reallocation!
    pub fn resize(&mut self, screen: ScreenSize) {
        if self.width == screen.w && self.height == screen.h {
            return;
        }
        self.width = screen.w;
        self.height = screen.h;
        let needed = (screen.w as usize) * (screen.h as usize) * 3;
        if self.pixels.len() != needed {
            self.pixels.resize(needed, 255);
        }
    }

    pub fn clear_paper(&mut self) {
        let p = self.theme.paper;
        if p.0 == p.1 && p.1 == p.2 {
            self.pixels.fill(p.0);
        } else {
            for px in self.pixels.as_chunks_mut::<3>().0 {
                px[0] = p.0;
                px[1] = p.1;
                px[2] = p.2;
            }
        }
    }

    fn glyph(&mut self, face: FontFace, px: f32, ch: char) -> &CachedGlyph {
        get_or_rasterize_glyph(&self.fonts, &mut self.glyph_cache, face, px, ch)
    }

    pub fn measure_text(&mut self, face: FontFace, px: f32, text: &str) -> f32 {
        let mut w = 0.0f32;
        for ch in text.chars() {
            w += self.glyph(face, px, ch).metrics.advance_width;
        }
        w
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &mut self,
        face: FontFace,
        px: f32,
        text: &str,
        x: f32,
        baseline_y: f32,
        ink: Rgb,
        clip: PixelRect,
    ) {
        let clip_x0 = clip.x0.max(0);
        let clip_y0 = clip.y0.max(0);
        let clip_x1 = clip.x1.min(self.width as i32);
        let clip_y1 = clip.y1.min(self.height as i32);
        if clip_x0 >= clip_x1 || clip_y0 >= clip_y1 {
            return;
        }
        let width = self.width as usize;
        let fonts = &self.fonts;
        let cache = &mut self.glyph_cache;
        let pixels = &mut self.pixels;
        let mut cursor_x = x;
        for ch in text.chars() {
            let g = get_or_rasterize_glyph(fonts, cache, face, px, ch);
            let gx0 = (cursor_x + g.metrics.xmin as f32).round() as i32;
            let gy0 = (baseline_y - g.metrics.ymin as f32 - g.metrics.height as f32).round() as i32;
            let gw = g.metrics.width as i32;
            let gh = g.metrics.height as i32;

            let y_start = (clip_y0 - gy0).max(0);
            let y_end = (clip_y1 - gy0).min(gh);
            let x_start = (clip_x0 - gx0).max(0);
            let x_end = (clip_x1 - gx0).min(gw);
            if y_start < y_end && x_start < x_end {
                let g_w = g.metrics.width;
                for row in y_start..y_end {
                    let py = (gy0 + row) as usize;
                    let dst_row = py * width;
                    let src_row = row as usize * g_w;
                    for col in x_start..x_end {
                        let alpha = g.bitmap[src_row + col as usize];
                        if alpha == 0 {
                            continue;
                        }
                        let px_i = (gx0 + col) as usize;
                        let idx = (dst_row + px_i) * 3;
                        if alpha == 255 {
                            pixels[idx] = ink.0;
                            pixels[idx + 1] = ink.1;
                            pixels[idx + 2] = ink.2;
                        } else {
                            let dst = Rgb(pixels[idx], pixels[idx + 1], pixels[idx + 2]);
                            let out = blend_rgb(dst, ink, alpha);
                            pixels[idx] = out.0;
                            pixels[idx + 1] = out.1;
                            pixels[idx + 2] = out.2;
                        }
                    }
                }
            }
            cursor_x += g.metrics.advance_width;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_centered(
        &mut self,
        face: FontFace,
        px: f32,
        text: &str,
        center_x: f32,
        center_y: f32,
        ink: Rgb,
        clip: PixelRect,
    ) {
        let w = self.measure_text(face, px, text);
        let baseline_y = center_y + px * 0.35;
        self.draw_text(face, px, text, center_x - w * 0.5, baseline_y, ink, clip);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_right(
        &mut self,
        face: FontFace,
        px: f32,
        text: &str,
        right_x: f32,
        baseline_y: f32,
        ink: Rgb,
        clip: PixelRect,
    ) {
        let w = self.measure_text(face, px, text);
        self.draw_text(face, px, text, right_x - w, baseline_y, ink, clip);
    }

    pub fn fill_rect(&mut self, rect: PixelRect, ink: Rgb, clip: PixelRect) {
        let r = rect.intersect(clip).clamp_to(self.screen_size());
        if r.is_empty() {
            return;
        }
        let stride = self.width as usize * 3;
        let x0_b = r.x0 as usize * 3;
        let x1_b = r.x1 as usize * 3;
        if ink.0 == ink.1 && ink.1 == ink.2 {
            for y in r.y0..r.y1 {
                let row = y as usize * stride;
                self.pixels[row + x0_b..row + x1_b].fill(ink.0);
            }
        } else {
            for y in r.y0..r.y1 {
                let row = y as usize * stride;
                for px in self.pixels[row + x0_b..row + x1_b].as_chunks_mut::<3>().0 {
                    px[0] = ink.0;
                    px[1] = ink.1;
                    px[2] = ink.2;
                }
            }
        }
    }

    pub fn stroke_rect(&mut self, rect: PixelRect, thickness: i32, ink: Rgb, clip: PixelRect) {
        let t = thickness.max(1);
        self.fill_rect(PixelRect::new(rect.x0, rect.y0, rect.x1, rect.y0 + t), ink, clip);
        self.fill_rect(PixelRect::new(rect.x0, rect.y1 - t, rect.x1, rect.y1), ink, clip);
        self.fill_rect(PixelRect::new(rect.x0, rect.y0, rect.x0 + t, rect.y1), ink, clip);
        self.fill_rect(PixelRect::new(rect.x1 - t, rect.y0, rect.x1, rect.y1), ink, clip);
    }

    pub fn draw_hline(&mut self, x0: i32, x1: i32, y: i32, thickness: i32, ink: Rgb, clip: PixelRect) {
        self.fill_rect(PixelRect::new(x0, y, x1, y + thickness.max(1)), ink, clip);
    }

    pub fn draw_vline(&mut self, x: i32, y0: i32, y1: i32, thickness: i32, ink: Rgb, clip: PixelRect) {
        self.fill_rect(PixelRect::new(x, y0, x + thickness.max(1), y1), ink, clip);
    }

    /// Computes the exact horizontal pixel range `[x0, x1)` on scanline `fy` that can lie within
    /// distance `pad` of segment `(ax, ay) -> (bx, by)` (ordered with `ay <= by`), avoiding
    /// checking empty off-diagonal pixels inside long diagonal bounding boxes.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn segment_scanline_x_range(
        fy: f32,
        ax: f32,
        ay: f32,
        bx: f32,
        by: f32,
        pad: f32,
        clip_x0: i32,
        clip_x1: i32,
    ) -> (i32, i32) {
        let dy = by - ay;
        if dy < 1e-3 {
            return (clip_x0, clip_x1);
        }
        let inv_dy = 1.0 / dy;
        let t_lo = ((fy - pad - ay) * inv_dy).clamp(0.0, 1.0);
        let t_hi = ((fy + pad - ay) * inv_dy).clamp(0.0, 1.0);
        let dx = bx - ax;
        let xa = ax + t_lo * dx;
        let xb = ax + t_hi * dx;
        let x0 = ((xa.min(xb) - pad).floor() as i32).max(clip_x0);
        let x1 = ((xa.max(xb) + pad).ceil() as i32 + 1).min(clip_x1);
        (x0, x1)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_aa_segment(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        width: f32,
        ink: Rgb,
        clip: PixelRect,
    ) {
        let radius = (width * 0.5).max(0.45);
        let pad = radius + 1.5;
        let min_x = (x0.min(x1) - pad).floor() as i32;
        let max_x = (x0.max(x1) + pad).ceil() as i32;
        let min_y = (y0.min(y1) - pad).floor() as i32;
        let max_y = (y0.max(y1) + pad).ceil() as i32;
        let r = PixelRect::new(min_x, min_y, max_x + 1, max_y + 1)
            .intersect(clip)
            .clamp_to(self.screen_size());
        if r.is_empty() {
            return;
        }

        let (ax, ay, bx, by) = if y0 <= y1 {
            (x0, y0, x1, y1)
        } else {
            (x1, y1, x0, y0)
        };
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len_sq = dx * dx + dy * dy;
        let inv_len_sq = if len_sq >= 1e-5 { 1.0 / len_sq } else { 0.0 };
        let stride = self.width as usize;

        for py in r.y0..r.y1 {
            let fy = py as f32 + 0.5;
            let (rx0, rx1) =
                Self::segment_scanline_x_range(fy, ax, ay, bx, by, pad, r.x0, r.x1);
            if rx0 >= rx1 {
                continue;
            }
            let row = py as usize * stride;
            for px in rx0..rx1 {
                let fx = px as f32 + 0.5;
                let dist = if len_sq < 1e-5 {
                    ((fx - x0).powi(2) + (fy - y0).powi(2)).sqrt()
                } else {
                    let t = (((fx - x0) * dx + (fy - y0) * dy) * inv_len_sq).clamp(0.0, 1.0);
                    let cx = x0 + t * dx;
                    let cy = y0 + t * dy;
                    ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt()
                };
                let cov = (radius + 0.55 - dist).clamp(0.0, 1.0);
                if cov > 0.01 {
                    let alpha = (cov * 255.0).round() as u8;
                    let idx = (row + px as usize) * 3;
                    let dst = Rgb(self.pixels[idx], self.pixels[idx + 1], self.pixels[idx + 2]);
                    let b = blend_rgb(dst, ink, alpha);
                    // Darken-preserving blend so pencil strokes never wash out black gridlines.
                    self.pixels[idx] = dst.0.min(b.0);
                    self.pixels[idx + 1] = dst.1.min(b.1);
                    self.pixels[idx + 2] = dst.2.min(b.2);
                }
            }
        }
    }

    /// Hard-edged pure-ink capsule with zero soft-gray anti-aliasing.
    /// Critical for E-Ink `WFM_DU` / `WFM_A2` live stylus trails, which ignore intermediate gray pixels.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_hard_segment(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        width: f32,
        ink: Rgb,
        clip: PixelRect,
    ) {
        let radius = (width * 0.5).max(1.0);
        let r_sq = radius * radius;
        let pad = radius + 1.0;
        let min_x = (x0.min(x1) - pad).floor() as i32;
        let max_x = (x0.max(x1) + pad).ceil() as i32;
        let min_y = (y0.min(y1) - pad).floor() as i32;
        let max_y = (y0.max(y1) + pad).ceil() as i32;
        let r = PixelRect::new(min_x, min_y, max_x + 1, max_y + 1)
            .intersect(clip)
            .clamp_to(self.screen_size());
        if r.is_empty() {
            return;
        }

        let (ax, ay, bx, by) = if y0 <= y1 {
            (x0, y0, x1, y1)
        } else {
            (x1, y1, x0, y0)
        };
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len_sq = dx * dx + dy * dy;
        let inv_len_sq = if len_sq >= 1e-5 { 1.0 / len_sq } else { 0.0 };
        let stride = self.width as usize;

        for py in r.y0..r.y1 {
            let fy = py as f32 + 0.5;
            let (rx0, rx1) =
                Self::segment_scanline_x_range(fy, ax, ay, bx, by, pad, r.x0, r.x1);
            if rx0 >= rx1 {
                continue;
            }
            let row = py as usize * stride;
            for px in rx0..rx1 {
                let fx = px as f32 + 0.5;
                let dist_sq = if len_sq < 1e-5 {
                    (fx - x0).powi(2) + (fy - y0).powi(2)
                } else {
                    let t = (((fx - x0) * dx + (fy - y0) * dy) * inv_len_sq).clamp(0.0, 1.0);
                    let cx = x0 + t * dx;
                    let cy = y0 + t * dy;
                    (fx - cx).powi(2) + (fy - cy).powi(2)
                };
                if dist_sq <= r_sq {
                    let idx = (row + px as usize) * 3;
                    self.pixels[idx] = self.pixels[idx].min(ink.0);
                    self.pixels[idx + 1] = self.pixels[idx + 1].min(ink.1);
                    self.pixels[idx + 2] = self.pixels[idx + 2].min(ink.2);
                }
            }
        }
    }

    /// Hard-edged opaque capsule segment (overwrites pixels directly so white icons render on dark fills).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_solid_segment(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        width: f32,
        ink: Rgb,
        clip: PixelRect,
    ) {
        let radius = (width * 0.5).max(1.0);
        let r_sq = radius * radius;
        let pad = radius + 1.0;
        let min_x = (x0.min(x1) - pad).floor() as i32;
        let max_x = (x0.max(x1) + pad).ceil() as i32;
        let min_y = (y0.min(y1) - pad).floor() as i32;
        let max_y = (y0.max(y1) + pad).ceil() as i32;
        let r = PixelRect::new(min_x, min_y, max_x + 1, max_y + 1)
            .intersect(clip)
            .clamp_to(self.screen_size());
        if r.is_empty() {
            return;
        }

        let (ax, ay, bx, by) = if y0 <= y1 {
            (x0, y0, x1, y1)
        } else {
            (x1, y1, x0, y0)
        };
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len_sq = dx * dx + dy * dy;
        let inv_len_sq = if len_sq >= 1e-5 { 1.0 / len_sq } else { 0.0 };
        let stride = self.width as usize;

        for py in r.y0..r.y1 {
            let fy = py as f32 + 0.5;
            let (rx0, rx1) =
                Self::segment_scanline_x_range(fy, ax, ay, bx, by, pad, r.x0, r.x1);
            if rx0 >= rx1 {
                continue;
            }
            let row = py as usize * stride;
            for px in rx0..rx1 {
                let fx = px as f32 + 0.5;
                let dist_sq = if len_sq < 1e-5 {
                    (fx - x0).powi(2) + (fy - y0).powi(2)
                } else {
                    let t = (((fx - x0) * dx + (fy - y0) * dy) * inv_len_sq).clamp(0.0, 1.0);
                    let cx = x0 + t * dx;
                    let cy = y0 + t * dy;
                    (fx - cx).powi(2) + (fy - cy).powi(2)
                };
                if dist_sq <= r_sq {
                    let idx = (row + px as usize) * 3;
                    self.pixels[idx] = ink.0;
                    self.pixels[idx + 1] = ink.1;
                    self.pixels[idx + 2] = ink.2;
                }
            }
        }
    }

    /// Crisp geometric vector checkmark (avoids font glyph dependency for `✓`).
    pub(crate) fn draw_checkmark(&mut self, rect: PixelRect, ink: Rgb, clip: PixelRect) {
        let w = rect.width() as f32;
        let h = rect.height() as f32;
        if w < 8.0 || h < 8.0 {
            return;
        }
        let stroke = (w.min(h) * 0.13).clamp(2.4, 5.0);
        let x0 = rect.x0 as f32 + w * 0.22;
        let y0 = rect.y0 as f32 + h * 0.52;
        let xm = rect.x0 as f32 + w * 0.42;
        let ym = rect.y0 as f32 + h * 0.74;
        let x1 = rect.x0 as f32 + w * 0.80;
        let y1 = rect.y0 as f32 + h * 0.28;
        self.draw_solid_segment(x0, y0, xm, ym, stroke, ink, clip);
        self.draw_solid_segment(xm, ym, x1, y1, stroke, ink, clip);
    }

    fn fill_trial_hatch(&mut self, rect: PixelRect, clip: PixelRect) {
        let r = rect.intersect(clip).clamp_to(self.screen_size());
        if r.is_empty() {
            return;
        }
        let t = self.theme;
        let stride = self.width as usize;
        for y in r.y0..r.y1 {
            let row = y as usize * stride;
            for x in r.x0..r.x1 {
                let band = (x + y).rem_euclid(6);
                let c = if band <= 1 { t.trial } else { t.trial_fill };
                let idx = (row + x as usize) * 3;
                self.pixels[idx] = c.0;
                self.pixels[idx + 1] = c.1;
                self.pixels[idx + 2] = c.2;
            }
        }
        self.stroke_rect(rect, 1, t.trial, clip);
    }

    fn draw_cell_cross(&mut self, rect: PixelRect, is_trial: bool, clip: PixelRect) {
        let s = rect.width().min(rect.height()) as f32;
        if s < 6.0 {
            return;
        }
        let pad = (s * 0.24).max(4.0);
        let x0 = rect.x0 as f32 + pad;
        let y0 = rect.y0 as f32 + pad;
        let x1 = rect.x1 as f32 - pad;
        let y1 = rect.y1 as f32 - pad;
        // Bold crisp stroke calibrated for Kaleido 3 (no white CFA cutouts!)
        let w = (s * 0.072).clamp(2.8, 4.6);
        let t = self.theme;
        let ink = if is_trial { t.trial } else { t.cross };
        self.draw_hard_segment(x0, y0, x1, y1, w, ink, clip);
        self.draw_hard_segment(x1, y0, x0, y1, w, ink, clip);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_stroke(
        &mut self,
        stroke: &Stroke,
        layout: &PuzzleLayout,
        viewport: Viewport,
        prefs: &Preferences,
        clip: PixelRect,
        skip_live_cells: Option<&ActiveGesture>,
    ) {
        if stroke.points.is_empty() {
            return;
        }
        // O(1) viewport culling: convert canonical grid bounds to page pixels, then screen pixels.
        let width_scale = viewport.zoom.sqrt();
        let pad = (stroke.base_width * 1.4 * width_scale + 4.0).ceil();
        let pb = layout.grid_bounds_to_page(stroke.bounds);
        let (bx0, by0) = viewport.page_to_screen(pb.min_x, pb.min_y, layout.header_h);
        let (bx1, by1) = viewport.page_to_screen(pb.max_x, pb.max_y, layout.header_h);
        let s_bounds = PixelRect::new(
            (bx0 - pad).floor() as i32,
            (by0 - pad).floor() as i32,
            (bx1 + pad).ceil() as i32,
            (by1 + pad).ceil() as i32,
        );
        if s_bounds.intersect(clip).is_empty() {
            return;
        }
        let t = self.theme;
        let base_ink = if stroke.is_trial { t.trial } else { t.graphite };

        if stroke.points.len() == 1 {
            let p = stroke.points[0];
            if let Some(gest) = skip_live_cells {
                if gest.is_cell_live_snapped(layout.grid_to_cell(p.x, p.y)) {
                    return;
                }
            }
            let (px, py) = layout.grid_to_page(p.x, p.y);
            let (sx, sy) = viewport.page_to_screen(px, py, layout.header_h);
            let w = (effective_nib_width(stroke.base_width, p.pressure, prefs) * width_scale).max(1.5);
            self.draw_hard_segment(sx, sy, sx + 0.1, sy + 0.1, w, base_ink, clip);
            return;
        }

        for seg in stroke.points.windows(2) {
            let a = seg[0];
            let b = seg[1];
            if let Some(gest) = skip_live_cells {
                let mx = 0.5 * (a.x + b.x);
                let my = 0.5 * (a.y + b.y);
                if gest.is_cell_live_snapped(layout.grid_to_cell(mx, my)) {
                    continue;
                }
            }
            let (apx, apy) = layout.grid_to_page(a.x, a.y);
            let (bpx, bpy) = layout.grid_to_page(b.x, b.y);
            let (ax, ay) = viewport.page_to_screen(apx, apy, layout.header_h);
            let (bx, by) = viewport.page_to_screen(bpx, bpy, layout.header_h);
            let p = 0.5 * (a.pressure + b.pressure);
            let w = (effective_nib_width(stroke.base_width, p, prefs) * width_scale).max(1.5);
            self.draw_hard_segment(ax, ay, bx, by, w, base_ink, clip);
        }
    }

    /// Draws one incremental live stylus segment from canonical grid-space points `a` -> `b`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_live_segment(
        &mut self,
        a: StrokePoint,
        b: StrokePoint,
        base_width: f32,
        is_trial: bool,
        viewport: Viewport,
        layout: &PuzzleLayout,
        prefs: &Preferences,
        sticky_left: Option<PixelRect>,
        sticky_top: Option<PixelRect>,
    ) -> PixelRect {
        let _ = is_trial;
        let mut clip = layout.body_clip();
        let (apx, apy) = layout.grid_to_page(a.x, a.y);
        let (bpx, bpy) = layout.grid_to_page(b.x, b.y);
        let (ax, ay) = viewport.page_to_screen(apx, apy, layout.header_h);
        let (bx, by) = viewport.page_to_screen(bpx, bpy, layout.header_h);
        let p = 0.5 * (a.pressure + b.pressure);
        let w = (effective_nib_width(base_width, p, prefs) * viewport.zoom.sqrt()).max(1.5);
        let pad = (w + 6.0).ceil() as i32;
        if let Some(ls) = sticky_left {
            if ay.max(by) + pad as f32 >= ls.y0 as f32 && ay.min(by) - pad as f32 <= ls.y1 as f32 {
                clip.x0 = clip.x0.max(ls.x1);
            }
        }
        if let Some(ts) = sticky_top {
            if ax.max(bx) + pad as f32 >= ts.x0 as f32 && ax.min(bx) - pad as f32 <= ts.x1 as f32 {
                clip.y0 = clip.y0.max(ts.y1);
            }
        }
        if clip.is_empty() {
            return PixelRect::new(0, 0, 0, 0);
        }
        // Live ink MUST be hard pure #000000 so Kobo E-Ink WFM_DU displays 100% of pixels immediately!
        // On pen-up, the clean WFM_GC16/GCC16 pass settles saved notes into crisp graphite or trial color.
        self.draw_hard_segment(ax, ay, bx, by, w, INK_BLACK, clip);
        PixelRect::new(
            ax.min(bx).floor() as i32 - pad,
            ay.min(by).floor() as i32 - pad,
            ax.max(bx).ceil() as i32 + pad,
            ay.max(by).ceil() as i32 + pad,
        )
        .intersect(clip)
        .clamp_to(self.screen_size())
    }

    // =========================================================================
    // PUZZLE PAGE — ADAPTS ACROSS INSTRUMENT / PAPERBACK / POCKET & 4-WAY ROTATION
    // =========================================================================

    /// Draws a vector battery icon + percentage right-aligned at `right_x`,
    /// returning the leftmost `x` coordinate drawn so adjacent elements never collide.
    pub fn draw_battery_badge(
        &mut self,
        right_x: i32,
        center_y: f32,
        bat: BatteryStatus,
        clip: PixelRect,
    ) -> i32 {
        let t = self.theme;
        let pct_str = if bat.charging {
            format!("+{}%", bat.percent)
        } else {
            format!("{}%", bat.percent)
        };
        let fg = if bat.is_low() {
            t.alert
        } else {
            t.muted
        };
        self.draw_text_right(
            if bat.is_low() { FontFace::Bold } else { FontFace::Medium },
            19.0,
            &pct_str,
            right_x as f32,
            center_y + 7.0,
            fg,
            clip,
        );
        let txt_w = self
            .measure_text(
                if bat.is_low() { FontFace::Bold } else { FontFace::Medium },
                19.0,
                &pct_str,
            )
            .ceil() as i32;

        // Crisp 28x15 vector battery shell to the left of percentage
        let icon_w = 28;
        let icon_h = 15;
        let nub_w = 3;
        let ix = right_x - txt_w - 8 - nub_w - icon_w;
        let iy = center_y.round() as i32 - icon_h / 2;
        let body = PixelRect::from_xywh(ix, iy, icon_w, icon_h);
        self.stroke_rect(body, 2, fg, clip);
        self.fill_rect(PixelRect::from_xywh(body.x1, iy + 4, nub_w, icon_h - 8), fg, clip);
        let inner_max = icon_w - 6;
        let fill_w = ((inner_max as f32 * (bat.percent as f32 / 100.0)).round() as i32)
            .clamp(0, inner_max);
        if fill_w > 0 {
            let fill_col = if bat.is_low() {
                t.alert
            } else if bat.charging {
                t.accent
            } else {
                t.ink
            };
            self.fill_rect(PixelRect::from_xywh(ix + 3, iy + 3, fill_w, icon_h - 6), fill_col, clip);
        }
        ix
    }

    /// Fast in-place update of the two 4 px clue-border hover alignment ticks,
    /// avoiding a full-page 2.1M-pixel CPU re-rasterization whenever the stylus glides across cells.
    pub fn update_hover_ticks_only(
        &mut self,
        puzzle: &Puzzle,
        layout: &PuzzleLayout,
        vp: Viewport,
        prev_cell: Option<(usize, usize)>,
        next_cell: Option<(usize, usize)>,
        zebra_bands: bool,
    ) {
        let clip = layout.body_clip();
        let (sticky_left, sticky_top, ..) = Self::sticky_clue_strips(puzzle, layout, vp, clip);
        if let Some(prev) = prev_cell {
            self.paint_hover_cell_ticks(
                layout,
                vp,
                prev,
                false,
                zebra_bands,
                sticky_left,
                sticky_top,
                clip,
            );
        }
        if let Some(next) = next_cell {
            self.paint_hover_cell_ticks(
                layout,
                vp,
                next,
                true,
                zebra_bands,
                sticky_left,
                sticky_top,
                clip,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_hover_cell_ticks(
        &mut self,
        layout: &PuzzleLayout,
        vp: Viewport,
        (hr, hc): (usize, usize),
        show: bool,
        zebra_bands: bool,
        sticky_left: Option<PixelRect>,
        sticky_top: Option<PixelRect>,
        clip: PixelRect,
    ) {
        let map_pt = |px: f32, py: f32| vp.page_to_screen(px, py, layout.header_h);
        let map_rect = |r: PixelRect| {
            let (x0, y0) = map_pt(r.x0 as f32, r.y0 as f32);
            let (x1, y1) = map_pt(r.x1 as f32, r.y1 as f32);
            PixelRect::new(
                x0.round() as i32,
                y0.round() as i32,
                x1.round() as i32,
                y1.round() as i32,
            )
        };
        let t = self.theme;
        let s_grid = map_rect(layout.grid_rect);
        let hr_rect = map_rect(layout.cell_rect(hr, hc));
        let row_color = if show {
            t.accent
        } else if zebra_bands && (hr / 5) % 2 == 1 {
            t.zebra
        } else {
            t.paper
        };
        let col_color = if show {
            t.accent
        } else if zebra_bands && (hc / 5) % 2 == 1 {
            t.zebra
        } else {
            t.paper
        };
        let row_x = sticky_left.map_or(s_grid.x0, |ls| ls.x1);
        let row_clip = match (sticky_left, sticky_top) {
            (Some(ls), Some(ts)) => PixelRect::new(ls.x0, ls.y0.max(ts.y1), ls.x1, ls.y1).intersect(clip),
            (Some(ls), None) => ls.intersect(clip),
            (None, Some(ts)) => PixelRect::new(clip.x0, clip.y0.max(ts.y1), clip.x1, clip.y1),
            (None, None) => clip,
        };
        let col_y = sticky_top.map_or(s_grid.y0, |ts| ts.y1);
        let col_clip = match (sticky_top, sticky_left) {
            (Some(ts), Some(ls)) => PixelRect::new(ts.x0.max(ls.x1), ts.y0, ts.x1, ts.y1).intersect(clip),
            (Some(ts), None) => ts.intersect(clip),
            (None, Some(ls)) => PixelRect::new(clip.x0.max(ls.x1), clip.y0, clip.x1, clip.y1),
            (None, None) => clip,
        };
        self.fill_rect(
            PixelRect::new(row_x - 6, hr_rect.y0 + 3, row_x - 2, hr_rect.y1 - 3),
            row_color,
            row_clip,
        );
        self.fill_rect(
            PixelRect::new(hr_rect.x0 + 3, col_y - 6, hr_rect.x1 - 3, col_y - 2),
            col_color,
            col_clip,
        );
    }

    /// Fast chrome-only redraw used for live 1-second timer ticks and minute clock updates
    /// so we NEVER re-rasterize the 6.37 MB puzzle grid just to advance a digit in the header/folio!
    #[allow(clippy::too_many_arguments)]
    pub fn render_puzzle_chrome_only(
        &mut self,
        puzzle: &Puzzle,
        doc: &PuzzleDoc,
        layout: &PuzzleLayout,
        eff_vp: Viewport,
        raw_pencil_held: bool,
        live_span_count: Option<usize>,
        clock_timer_text: Option<&str>,
        battery: Option<BatteryStatus>,
    ) {
        let full = self.full_rect();
        let sw = self.width as i32;
        let sh = self.height as i32;
        let t = self.theme;

        let mut tags: Vec<String> = Vec::new();
        if raw_pencil_held {
            tags.push("RAW PENCIL".into());
        }
        if doc.trial_active {
            tags.push("TRIAL".into());
        }
        if let Some(n) = live_span_count {
            tags.push(format!("{}", n));
        }
        if eff_vp.is_zoomed() {
            tags.push(format!("{}%", (eff_vp.zoom * 100.0).round() as i32));
        }
        let status_str = tags.join("  ");

        match layout.style {
            DesignStyle::Instrument => {
                self.fill_rect(PixelRect::new(0, 0, sw, layout.header_h), t.paper, full);
                self.draw_hline(0, sw, layout.header_h - 2, 2, t.ink, full);

                let mid_y = layout.header_h as f32 * 0.5;
                self.draw_back_chevron(28.0, mid_y, t.ink, full);
                self.draw_text(FontFace::SemiBold, 27.0, "Library", 50.0, mid_y + 9.5, t.ink, full);
                self.draw_vline(200, 14, layout.header_h - 16, 2, t.light_rule, full);

                let id_str = format!("#{:02}", puzzle.number);
                self.draw_text(FontFace::Bold, 29.0, &id_str, 224.0, mid_y + 10.0, t.ink, full);
                let dim = format!("{}×{}", puzzle.width, puzzle.height);
                self.draw_text(FontFace::Medium, 23.0, &dim, 298.0, mid_y + 9.0, t.muted, full);

                // Right-aligned telemetry strip left of Menu: [TRIAL]   00:14 · 14:32   [▮▮] 88%  | Menu
                let mut right_anchor = sw - 200;
                if let Some(bat) = battery {
                    let left_x = self.draw_battery_badge(right_anchor, mid_y, bat, full);
                    right_anchor = left_x - 20;
                }
                if let Some(ct) = clock_timer_text {
                    if !ct.is_empty() {
                        // Black numerals so non-flashing WFM_DU updates stay crisp
                        self.draw_text_right(
                            FontFace::SemiBold,
                            22.0,
                            ct,
                            right_anchor as f32,
                            mid_y + 8.0,
                            t.ink,
                            full,
                        );
                        let ct_w = self.measure_text(FontFace::SemiBold, 22.0, ct).ceil() as i32;
                        right_anchor -= ct_w + 20;
                    }
                }

                if !status_str.is_empty() {
                    let tw = self.measure_text(FontFace::Bold, 19.0, &status_str);
                    let pill_h = (layout.header_h - 24).clamp(34, 40);
                    let pill_y = (layout.header_h - pill_h) / 2;
                    let pill = PixelRect::from_xywh(
                        right_anchor - tw as i32 - 26,
                        pill_y,
                        tw as i32 + 26,
                        pill_h,
                    );
                    let pill_bg = if doc.trial_active { t.trial } else { t.seg_active };
                    self.fill_rect(pill, pill_bg, full);
                    self.draw_text_centered(
                        FontFace::Bold,
                        19.0,
                        &status_str,
                        (pill.x0 + pill.x1) as f32 * 0.5,
                        (pill.y0 + pill.y1) as f32 * 0.5,
                        INK_WHITE,
                        full,
                    );
                    right_anchor = pill.x0 - 16;
                }

                if doc.solved {
                    let badge_y = (layout.header_h - 34) / 2;
                    let solved_badge = PixelRect::from_xywh(392, badge_y, 96, 34);
                    self.fill_rect(solved_badge, t.accent, full);
                    self.draw_text_centered(
                        FontFace::Bold,
                        17.0,
                        "SOLVED",
                        (solved_badge.x0 + solved_badge.x1) as f32 * 0.5,
                        (solved_badge.y0 + solved_badge.y1) as f32 * 0.5,
                        INK_WHITE,
                        full,
                    );
                    let max_title_x = (right_anchor - 12).max(500);
                    let avail_w = (max_title_x - 500) as f32;
                    if avail_w > 24.0 {
                        let fitted = self.fit_text_width(FontFace::SemiBold, 23.0, &puzzle.title, avail_w);
                        let title_clip = PixelRect::new(500, 0, max_title_x, layout.header_h).intersect(full);
                        self.draw_text(
                            FontFace::SemiBold,
                            23.0,
                            &fitted,
                            500.0,
                            mid_y + 8.5,
                            t.accent,
                            title_clip,
                        );
                    }
                }

                self.draw_vline(sw - 184, 14, layout.header_h - 16, 2, t.light_rule, full);
                self.draw_text_centered(
                    FontFace::SemiBold,
                    26.0,
                    "Menu",
                    sw as f32 - 92.0,
                    mid_y,
                    t.ink,
                    full,
                );
            }
            DesignStyle::Paperback => {
                let fy = sh - layout.footer_h;
                let cy = fy as f32 + layout.footer_h as f32 * 0.52;
                self.fill_rect(PixelRect::new(0, fy, sw, sh), t.paper, full);

                self.draw_text(FontFace::SemiBold, 25.0, "Library", 42.0, cy + 8.0, t.ink, full);

                let bat_left = if let Some(bat) = battery {
                    self.draw_battery_badge(sw - 134, cy, bat, full)
                } else {
                    sw - 140
                };
                self.draw_text_right(
                    FontFace::SemiBold,
                    25.0,
                    "Menu",
                    sw as f32 - 42.0,
                    cy + 8.0,
                    t.ink,
                    full,
                );

                let ct_suffix = clock_timer_text
                    .filter(|ct| !ct.is_empty())
                    .map(|ct| format!("   ·   {}", ct))
                    .unwrap_or_default();
                let mid_clip = PixelRect::new(160, fy, (bat_left - 12).max(160), sh).intersect(full);
                let mid_max_w = (mid_clip.width() as f32).max(0.0);
                let mut mid = if !status_str.is_empty() {
                    format!("p. {}   [{}]{}", puzzle.number, status_str, ct_suffix)
                } else if doc.solved {
                    let prefix = format!("p. {}  —  ", puzzle.number);
                    let reserved = self.measure_text(FontFace::Medium, 22.0, &prefix)
                        + self.measure_text(FontFace::Medium, 22.0, &ct_suffix);
                    let title_cap = if self.is_landscape() { 32 } else { 18 };
                    let short_title = truncate_label(&puzzle.title, title_cap);
                    let fitted_title = self.fit_text_width(
                        FontFace::Medium,
                        22.0,
                        &short_title,
                        (mid_max_w - reserved).max(40.0),
                    );
                    format!("{}{}{}", prefix, fitted_title, ct_suffix)
                } else {
                    format!("p. {}{}", puzzle.number, ct_suffix)
                };
                mid = self.fit_text_width(FontFace::Medium, 22.0, &mid, mid_max_w);
                self.draw_text_centered(
                    FontFace::Medium,
                    22.0,
                    &mid,
                    sw as f32 * 0.5,
                    cy,
                    if doc.trial_active {
                        t.trial
                    } else if doc.solved {
                        t.accent
                    } else {
                        t.ink
                    },
                    mid_clip,
                );
            }
            DesignStyle::Pocket => {
                let fy = sh - layout.footer_h;
                let btn_h = (layout.footer_h - 24).clamp(48, 58);
                let btn_y = fy + (layout.footer_h - btn_h) / 2 + 2;
                self.fill_rect(PixelRect::new(0, fy, sw, sh), t.paper, full);
                self.draw_hline(34, sw - 34, fy, 3, t.ink, full);

                let idx_btn = PixelRect::from_xywh(34, btn_y, 176, btn_h);
                self.stroke_rect(idx_btn, 2, t.ink, full);
                self.draw_text_centered(
                    FontFace::Bold,
                    23.0,
                    "LIBRARY",
                    (idx_btn.x0 + idx_btn.x1) as f32 * 0.5,
                    (idx_btn.y0 + idx_btn.y1) as f32 * 0.5,
                    t.ink,
                    full,
                );

                let cy = (idx_btn.y0 + idx_btn.y1) as f32 * 0.5;
                let bat_left = if let Some(bat) = battery {
                    self.draw_battery_badge(sw - 228, cy, bat, full)
                } else {
                    sw - 224
                };

                let ct_suffix = clock_timer_text
                    .filter(|ct| !ct.is_empty())
                    .map(|ct| format!("   ·   {}", ct))
                    .unwrap_or_default();
                let center_clip =
                    PixelRect::new(224, fy, (bat_left - 12).max(224), sh).intersect(full);
                let center_max_w = (center_clip.width() as f32).max(0.0);
                let mut center_txt = if !status_str.is_empty() {
                    format!("{}{}", status_str, ct_suffix)
                } else if doc.solved {
                    let prefix = format!("#{:02}  ", puzzle.number);
                    let reserved = self.measure_text(FontFace::Bold, 23.0, &prefix)
                        + self.measure_text(FontFace::Bold, 23.0, &ct_suffix);
                    let title_cap = if self.is_landscape() { 32 } else { 18 };
                    let short_title = truncate_label(&puzzle.title, title_cap);
                    let fitted_title = self.fit_text_width(
                        FontFace::Bold,
                        23.0,
                        &short_title,
                        (center_max_w - reserved).max(40.0),
                    );
                    format!("{}{}{}", prefix, fitted_title, ct_suffix)
                } else {
                    format!("{} × {}{}", puzzle.width, puzzle.height, ct_suffix)
                };
                center_txt = self.fit_text_width(FontFace::Bold, 23.0, &center_txt, center_max_w);
                self.draw_text_centered(
                    FontFace::Bold,
                    23.0,
                    &center_txt,
                    sw as f32 * 0.5,
                    cy,
                    if doc.trial_active {
                        t.trial
                    } else if doc.solved {
                        t.accent
                    } else {
                        t.ink
                    },
                    center_clip,
                );

                let menu_btn = PixelRect::from_xywh(sw - 210, btn_y, 176, btn_h);
                self.fill_rect(menu_btn, t.seg_active, full);
                self.draw_text_centered(
                    FontFace::Bold,
                    23.0,
                    "MENU",
                    (menu_btn.x0 + menu_btn.x1) as f32 * 0.5,
                    (menu_btn.y0 + menu_btn.y1) as f32 * 0.5,
                    INK_WHITE,
                    full,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_puzzle_page(
        &mut self,
        puzzle: &Puzzle,
        doc: &PuzzleDoc,
        meta: &LibraryMeta,
        layout: &PuzzleLayout,
        viewport: Viewport,
        prefs: &Preferences,
        active_gesture: Option<&ActiveGesture>,
        hover_page: Option<(f32, f32)>,
        raw_pencil_held: bool,
        lean_back_peek: bool,
        hide_notes_peek: bool,
        live_span_count: Option<usize>,
        clock_timer_text: Option<&str>,
        battery: Option<BatteryStatus>,
        check_message: Option<&str>,
        menu_open: bool,
        confirm_reset: bool,
        confirm_remove: bool,
    ) -> Vec<HitRegion<MenuAction>> {
        self.clear_paper();
        let full = self.full_rect();
        let sw = self.width as i32;
        let sh = self.height as i32;

        let eff_vp = if lean_back_peek {
            Viewport::default()
        } else {
            viewport
        };
        let eff_hide_notes = hide_notes_peek || (lean_back_peek && !viewport.is_zoomed());
        let body_clip = layout.body_clip();

        // 1. Main puzzle board + pencil strokes
        self.render_puzzle_board(
            puzzle,
            doc,
            layout,
            eff_vp,
            prefs,
            active_gesture,
            eff_hide_notes,
            body_clip,
        );

        // 2. Sticky clues when zoomed in
        let (sticky_left, sticky_top) = if eff_vp.is_zoomed() {
            self.render_sticky_clues(puzzle, doc, layout, eff_vp, prefs, body_clip);
            let (ls, ts, ..) = Self::sticky_clue_strips(puzzle, layout, eff_vp, body_clip);
            (ls, ts)
        } else {
            (None, None)
        };

        // 2b. Accent hover alignment ticks (drawn after sticky clues so they pin cleanly to sticky borders when zoomed!)
        if prefs.hover_margin_ticks {
            if let Some((hx, hy)) = hover_page {
                if let Some((hr, hc)) = layout.page_to_cell(hx, hy) {
                    self.paint_hover_cell_ticks(
                        layout,
                        eff_vp,
                        (hr, hc),
                        true,
                        prefs.clue_zebra_bands,
                        sticky_left,
                        sticky_top,
                        body_clip,
                    );
                }
            }
        }

        let t = self.theme;
        // 3 & 4. Style-specific chrome (with live timer, clock, battery, and active momentary pills)
        self.render_puzzle_chrome_only(
            puzzle,
            doc,
            layout,
            eff_vp,
            raw_pencil_held,
            live_span_count,
            clock_timer_text,
            battery,
        );

        // 5. Explicit Check Answer Key banner (only shown when explicitly requested)
        if let Some(msg) = check_message {
            let y0 = if layout.footer_h > 0 {
                sh - layout.footer_h - 70
            } else {
                sh - 72
            };
            let pad_x = if self.is_landscape() { 260 } else { 140 };
            let bar = PixelRect::new(pad_x, y0, sw - pad_x, y0 + 54);
            let bar_bg = if msg.contains("misplaced") {
                t.alert
            } else if msg.contains("Exact match") {
                t.accent
            } else {
                t.seg_active
            };
            self.fill_rect(bar, bar_bg, full);
            let msg_fit = self.fit_text_width(
                FontFace::SemiBold,
                22.0,
                msg,
                (bar.width() - 28).max(80) as f32,
            );
            let bar_clip = PixelRect::new(bar.x0 + 12, bar.y0, bar.x1 - 12, bar.y1).intersect(full);
            self.draw_text_centered(
                FontFace::SemiBold,
                22.0,
                &msg_fit,
                sw as f32 * 0.5,
                (bar.y0 + bar.y1) as f32 * 0.5,
                INK_WHITE,
                bar_clip,
            );
        }

        // 6. Quiet pop-over menu (anchored to top-right in Instrument, bottom-right in Paperback/Pocket)
        if menu_open {
            self.render_corner_menu(
                puzzle,
                doc,
                meta,
                viewport,
                layout,
                confirm_reset,
                confirm_remove,
                full,
            )
        } else {
            Vec::new()
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_puzzle_board(
        &mut self,
        puzzle: &Puzzle,
        doc: &PuzzleDoc,
        layout: &PuzzleLayout,
        vp: Viewport,
        prefs: &Preferences,
        active_gesture: Option<&ActiveGesture>,
        hide_notes: bool,
        clip: PixelRect,
    ) {
        let map_pt = |px: f32, py: f32| vp.page_to_screen(px, py, layout.header_h);
        let map_rect = |r: PixelRect| {
            let (x0, y0) = map_pt(r.x0 as f32, r.y0 as f32);
            let (x1, y1) = map_pt(r.x1 as f32, r.y1 as f32);
            PixelRect::new(x0.round() as i32, y0.round() as i32, x1.round() as i32, y1.round() as i32)
        };

        let t = self.theme;
        let s_grid = map_rect(layout.grid_rect);
        let s_preview = map_rect(layout.preview_rect);
        let s_row_clues = PixelRect::new(s_preview.x0, s_grid.y0, s_grid.x0, s_grid.y1);
        let s_col_clues = PixelRect::new(s_grid.x0, s_preview.y0, s_grid.x1, s_grid.y0);

        // A. Subtle alternating 5-block clue shading bands
        if prefs.clue_zebra_bands {
            for r in 0..puzzle.height {
                if (r / 5) % 2 == 1 {
                    let y0 = map_pt(0.0, (layout.grid_rect.y0 + r as i32 * layout.cell_size) as f32).1.round() as i32;
                    let y1 = map_pt(0.0, (layout.grid_rect.y0 + (r + 1) as i32 * layout.cell_size) as f32).1.round() as i32;
                    self.fill_rect(PixelRect::new(s_row_clues.x0, y0, s_row_clues.x1, y1), t.zebra, clip);
                }
            }
            for c in 0..puzzle.width {
                if (c / 5) % 2 == 1 {
                    let x0 = map_pt((layout.grid_rect.x0 + c as i32 * layout.cell_size) as f32, 0.0).0.round() as i32;
                    let x1 = map_pt((layout.grid_rect.x0 + (c + 1) as i32 * layout.cell_size) as f32, 0.0).0.round() as i32;
                    self.fill_rect(PixelRect::new(x0, s_col_clues.y0, x1, s_col_clues.y1), t.zebra, clip);
                }
            }
        }

        // B. Filled cells (pure 300 PPI carbon black!), Trial hatches, Uniform X marks
        for r in 0..puzzle.height {
            for c in 0..puzzle.width {
                let state = doc.cell(r, c);
                if state == CellState::Empty {
                    continue;
                }
                let cr = map_rect(layout.cell_rect(r, c));
                if cr.intersect(clip).is_empty() {
                    continue;
                }
                match state {
                    CellState::Filled => self.fill_rect(cr, t.ink, clip),
                    CellState::TrialFilled => self.fill_trial_hatch(cr, clip),
                    CellState::Crossed => self.draw_cell_cross(cr, false, clip),
                    CellState::TrialCrossed => self.draw_cell_cross(cr, true, clip),
                    CellState::Empty => {}
                }
            }
        }

        // C. Crisp print grid rules (2 px minor lines eliminate Kaleido 3 CFA speckle!)
        let cell_screen = layout.cell_size as f32 * vp.zoom;
        let minor_t = if cell_screen >= 32.0 { 2 } else { 1 };
        let major_t = match layout.style {
            DesignStyle::Pocket => if cell_screen >= 36.0 { 5 } else { 4 },
            _ => if cell_screen >= 36.0 { 4 } else { 3 },
        };

        for r in 0..=puzzle.height {
            let y = map_pt(0.0, (layout.grid_rect.y0 + r as i32 * layout.cell_size) as f32).1.round() as i32;
            let is_major = r == 0 || r == puzzle.height || r % 5 == 0;
            let thick = if is_major { major_t } else { minor_t };
            let ink = if is_major { t.ink } else { t.light_rule };
            self.draw_hline(s_row_clues.x0, s_grid.x1, y - thick / 2, thick, ink, clip);
        }

        for c in 0..=puzzle.width {
            let x = map_pt((layout.grid_rect.x0 + c as i32 * layout.cell_size) as f32, 0.0).0.round() as i32;
            let is_major = c == 0 || c == puzzle.width || c % 5 == 0;
            let thick = if is_major { major_t } else { minor_t };
            let ink = if is_major { t.ink } else { t.light_rule };
            self.draw_vline(x - thick / 2, s_col_clues.y0, s_grid.y1, thick, ink, clip);
        }

        let outer_rect = PixelRect::new(s_preview.x0, s_preview.y0, s_grid.x1, s_grid.y1);
        match layout.style {
            DesignStyle::Pocket => {
                self.stroke_rect(outer_rect.expand(5), 3, t.ink, clip);
                self.stroke_rect(outer_rect, 2, t.ink, clip);
                self.stroke_rect(s_grid, 4, t.ink, clip);
            }
            DesignStyle::Paperback => {
                self.stroke_rect(outer_rect, 2, t.ink, clip);
                self.stroke_rect(s_grid, 3, t.ink, clip);
            }
            DesignStyle::Instrument => {
                self.stroke_rect(outer_rect, 2, t.ink, clip);
                self.stroke_rect(s_grid, 3, t.ink, clip);
            }
        }

        // D. Grotesque Condensed Clue Numbers (pure 300 PPI black)
        let row_pitch = layout.row_clue_pitch * vp.zoom;
        let col_pitch = layout.col_clue_pitch * vp.zoom;
        let clue_px = (layout.clue_font_px * vp.zoom)
            .min(row_pitch.min(col_pitch) * 1.15)
            .clamp(8.0, 62.0);
        let clue_face = if layout.style == DesignStyle::Pocket {
            FontFace::CondBold
        } else {
            FontFace::CondSemiBold
        };
        let mut nbuf = [0u8; 20];

        for (r, clues) in puzzle.row_clues.iter().enumerate() {
            if clues.is_empty() {
                continue;
            }
            let cy = map_pt(0.0, layout.cell_center(r, 0).1).1;
            if cy < clip.y0 as f32 - 40.0 || cy > clip.y1 as f32 + 40.0 {
                continue;
            }
            for (i, &val) in clues.iter().rev().enumerate() {
                let cx = s_grid.x0 as f32 - (i as f32 + 0.58) * row_pitch;
                self.draw_text_centered(
                    clue_face,
                    clue_px,
                    fmt_usize(val as usize, &mut nbuf),
                    cx,
                    cy,
                    t.ink,
                    clip,
                );
            }
        }

        for (c, clues) in puzzle.col_clues.iter().enumerate() {
            if clues.is_empty() {
                continue;
            }
            let cx = map_pt(layout.cell_center(0, c).0, 0.0).0;
            if cx < clip.x0 as f32 - 40.0 || cx > clip.x1 as f32 + 40.0 {
                continue;
            }
            for (i, &val) in clues.iter().rev().enumerate() {
                let cy = s_grid.y0 as f32 - (i as f32 + 0.58) * col_pitch;
                self.draw_text_centered(
                    clue_face,
                    clue_px,
                    fmt_usize(val as usize, &mut nbuf),
                    cx,
                    cy,
                    t.ink,
                    clip,
                );
            }
        }

        // E. Subtle 5 / 10 / 15 outer index ticks
        if prefs.border_index_ticks {
            let tick_px = (clue_px * 0.62).clamp(8.0, 22.0);
            let tick_off = if layout.style == DesignStyle::Pocket { 22.0 } else { 17.0 };
            for r in (5..=puzzle.height).step_by(5) {
                let cy = map_pt(0.0, layout.cell_center(r - 1, 0).1).1;
                self.draw_text_centered(
                    FontFace::CondSemiBold,
                    tick_px,
                    fmt_usize(r, &mut nbuf),
                    s_grid.x1 as f32 + tick_off * vp.zoom.min(1.4),
                    cy,
                    t.muted,
                    clip,
                );
            }
            for c in (5..=puzzle.width).step_by(5) {
                let cx = map_pt(layout.cell_center(0, c - 1).0, 0.0).0;
                self.draw_text_centered(
                    FontFace::CondSemiBold,
                    tick_px,
                    fmt_usize(c, &mut nbuf),
                    cx,
                    s_grid.y1 as f32 + tick_off * vp.zoom.min(1.4),
                    t.muted,
                    clip,
                );
            }
        }

        // F. Top-left dead corner box — distinct per visual style!
        self.render_corner_box(puzzle, doc, layout.style, s_preview, prefs.mini_preview_corner, clip);

        // G. Freehand graphite pencil strokes (canonical grid space -> pixel-locked across rotations!)
        if !hide_notes {
            for stroke in &doc.strokes {
                self.draw_stroke(stroke, layout, vp, prefs, clip, None);
            }
            if let Some(gest) = active_gesture {
                if let Some(stroke) = &gest.stroke {
                    self.draw_stroke(stroke, layout, vp, prefs, clip, Some(gest));
                }
            }
        }
    }

    fn render_corner_box(
        &mut self,
        puzzle: &Puzzle,
        doc: &PuzzleDoc,
        style: DesignStyle,
        box_rect: PixelRect,
        show_mini: bool,
        clip: PixelRect,
    ) {
        let t = self.theme;
        match style {
            DesignStyle::Instrument => {
                if show_mini {
                    self.render_mini_preview(puzzle, doc, box_rect, clip);
                }
            }
            DesignStyle::Paperback => {
                let h = box_rect.height();
                if show_mini && doc.filled_count() > 0 && h >= 110 {
                    let top_h = (h * 38) / 100;
                    let num = format!("#{}", puzzle.number);
                    self.draw_text_centered(
                        FontFace::Bold,
                        (top_h as f32 * 0.56).clamp(18.0, 34.0),
                        &num,
                        (box_rect.x0 + box_rect.x1) as f32 * 0.5,
                        box_rect.y0 as f32 + top_h as f32 * 0.52,
                        t.ink,
                        clip,
                    );
                    let preview_sub = PixelRect::new(
                        box_rect.x0,
                        box_rect.y0 + top_h,
                        box_rect.x1,
                        box_rect.y1,
                    );
                    self.render_mini_preview(puzzle, doc, preview_sub, clip);
                } else {
                    let cx = (box_rect.x0 + box_rect.x1) as f32 * 0.5;
                    let cy = (box_rect.y0 + box_rect.y1) as f32 * 0.5;
                    let num_px = (box_rect.width().min(h) as f32 * 0.34).clamp(24.0, 48.0);
                    self.draw_text_centered(
                        FontFace::Bold,
                        num_px,
                        &format!("#{}", puzzle.number),
                        cx,
                        cy - 12.0,
                        t.ink,
                        clip,
                    );
                    let dim = format!("{}×{}", puzzle.width, puzzle.height);
                    self.draw_text_centered(
                        FontFace::Medium,
                        (num_px * 0.44).clamp(15.0, 22.0),
                        &dim,
                        cx,
                        cy + num_px * 0.52,
                        t.muted,
                        clip,
                    );
                }
            }
            DesignStyle::Pocket => {
                let bw = box_rect.width();
                let bh = box_rect.height();
                if show_mini && doc.filled_count() > 0 && bh >= 115 {
                    let badge_h = (bh * 34 / 100).clamp(32, 46);
                    let badge = PixelRect::new(box_rect.x0 + 4, box_rect.y0 + 4, box_rect.x1 - 4, box_rect.y0 + 4 + badge_h);
                    self.fill_rect(badge, t.seg_active, clip);
                    self.draw_text_centered(
                        FontFace::Bold,
                        (badge_h as f32 * 0.64).clamp(18.0, 30.0),
                        &format!("{:02}", puzzle.number),
                        (badge.x0 + badge.x1) as f32 * 0.5,
                        (badge.y0 + badge.y1) as f32 * 0.5,
                        INK_WHITE,
                        clip,
                    );
                    let sub = PixelRect::new(box_rect.x0, badge.y1 + 2, box_rect.x1, box_rect.y1);
                    self.render_mini_preview(puzzle, doc, sub, clip);
                } else {
                    let side = (bw.min(bh) * 62 / 100).clamp(48, 86);
                    let ox = box_rect.x0 + (bw - side) / 2;
                    let oy = box_rect.y0 + (bh - side) / 2 - 8;
                    let blk = PixelRect::from_xywh(ox, oy, side, side);
                    self.fill_rect(blk, t.seg_active, clip);
                    self.draw_text_centered(
                        FontFace::Bold,
                        (side as f32 * 0.58).clamp(24.0, 48.0),
                        &format!("{:02}", puzzle.number),
                        (blk.x0 + blk.x1) as f32 * 0.5,
                        (blk.y0 + blk.y1) as f32 * 0.5,
                        INK_WHITE,
                        clip,
                    );
                    self.draw_difficulty_bars(
                        puzzle.difficulty,
                        (box_rect.x0 + box_rect.x1) / 2 - 34,
                        blk.y1 + 10,
                        clip,
                    );
                }
            }
        }
    }

    pub(crate) fn render_mini_preview(
        &mut self,
        puzzle: &Puzzle,
        doc: &PuzzleDoc,
        box_rect: PixelRect,
        clip: PixelRect,
    ) {
        let t = self.theme;
        let pad = (box_rect.width().min(box_rect.height()) / 10).clamp(6, 18);
        let inner = PixelRect::new(
            box_rect.x0 + pad,
            box_rect.y0 + pad,
            box_rect.x1 - pad,
            box_rect.y1 - pad,
        );
        if inner.width() < 12 || inner.height() < 12 {
            return;
        }
        let w = puzzle.width.max(1) as i32;
        let h = puzzle.height.max(1) as i32;
        let px_per_cell = (inner.width() / w).min(inner.height() / h);
        if px_per_cell >= 1 {
            let pw = px_per_cell * w;
            let ph = px_per_cell * h;
            let ox = inner.x0 + (inner.width() - pw) / 2;
            let oy = inner.y0 + (inner.height() - ph) / 2;
            let frame = PixelRect::from_xywh(ox - 3, oy - 3, pw + 6, ph + 6);
            self.fill_rect(frame, t.paper, clip);
            self.stroke_rect(frame, 1, t.light_rule, clip);

            for r in 0..puzzle.height {
                for c in 0..puzzle.width {
                    let st = doc.cell(r, c);
                    if st.is_filled() {
                        let ink = if st.is_trial() { t.trial } else { t.ink };
                        self.fill_rect(
                            PixelRect::from_xywh(
                                ox + c as i32 * px_per_cell,
                                oy + r as i32 * px_per_cell,
                                px_per_cell,
                                px_per_cell,
                            ),
                            ink,
                            clip,
                        );
                    }
                }
            }
        } else {
            // Very large grid in a small preview tile: scale proportionally to fit cleanly inside `inner`.
            let scale = (inner.width() as f32 / w as f32).min(inner.height() as f32 / h as f32);
            let pw = ((w as f32 * scale).round() as i32).max(1);
            let ph = ((h as f32 * scale).round() as i32).max(1);
            let ox = inner.x0 + (inner.width() - pw) / 2;
            let oy = inner.y0 + (inner.height() - ph) / 2;
            let frame = PixelRect::from_xywh(ox - 2, oy - 2, pw + 4, ph + 4);
            self.fill_rect(frame, t.paper, clip);
            self.stroke_rect(frame, 1, t.light_rule, clip);

            for r in 0..puzzle.height {
                let y0 = oy + (r as f32 * scale).floor() as i32;
                let y1 = (oy + ((r + 1) as f32 * scale).ceil() as i32).max(y0 + 1);
                for c in 0..puzzle.width {
                    let st = doc.cell(r, c);
                    if st.is_filled() {
                        let x0 = ox + (c as f32 * scale).floor() as i32;
                        let x1 = (ox + ((c + 1) as f32 * scale).ceil() as i32).max(x0 + 1);
                        let ink = if st.is_trial() { t.trial } else { t.ink };
                        self.fill_rect(PixelRect::new(x0, y0, x1, y1), ink, clip);
                    }
                }
            }
        }
    }

    /// Computes screen rectangles `(left_strip, top_strip)` and auto-fitted `(clue_px, row_pitch, col_pitch)`
    /// for zoomed sticky clue overlays so drawing and input blocking share the exact same bounds.
    pub fn sticky_clue_strips(
        puzzle: &Puzzle,
        layout: &PuzzleLayout,
        vp: Viewport,
        body_clip: PixelRect,
    ) -> (Option<PixelRect>, Option<PixelRect>, f32, f32, f32) {
        if !vp.is_zoomed() {
            return (None, None, 0.0, 0.0, 0.0);
        }
        let (gx0, gy0) = vp.page_to_screen(
            layout.grid_rect.x0 as f32,
            layout.grid_rect.y0 as f32,
            layout.header_h,
        );
        let (gx1, gy1) = vp.page_to_screen(
            layout.grid_rect.x1 as f32,
            layout.grid_rect.y1 as f32,
            layout.header_h,
        );
        let need_left = gx0 < 0.0 && gx1 > 0.0;
        let need_top = gy0 < body_clip.y0 as f32 && gy1 > body_clip.y0 as f32;
        if !need_left && !need_top {
            return (None, None, 0.0, 0.0, 0.0);
        }

        let max_row = puzzle.max_row_clue_len().max(2) as f32;
        let max_col = puzzle.max_col_clue_len().max(2) as f32;
        let raw_row_pitch = (layout.row_clue_pitch * vp.zoom).clamp(18.0, 44.0);
        let raw_col_pitch = (layout.col_clue_pitch * vp.zoom).clamp(18.0, 44.0);
        let sticky_w = ((max_row * raw_row_pitch + 14.0).ceil() as i32).min(320);
        let sticky_h = ((max_col * raw_col_pitch + 14.0).ceil() as i32).min(320);

        let row_pitch = ((sticky_w as f32 - 12.0) / max_row)
            .min(raw_row_pitch)
            .max(12.0);
        let col_pitch = ((sticky_h as f32 - 12.0) / max_col)
            .min(raw_col_pitch)
            .max(12.0);
        let clue_px = (layout.clue_font_px * vp.zoom)
            .min(row_pitch.min(col_pitch) * 0.96)
            .clamp(13.0, 42.0);

        let left_y0 = if need_top {
            body_clip.y0
        } else {
            (gy0.floor() as i32).max(body_clip.y0)
        };
        let left_y1 = (gy1.ceil() as i32).min(body_clip.y1);
        let left_strip = (need_left && left_y1 > left_y0)
            .then(|| PixelRect::new(0, left_y0, sticky_w, left_y1));

        let top_x0 = if need_left {
            0
        } else {
            (gx0.floor() as i32).max(0)
        };
        let top_x1 = (gx1.ceil() as i32).min(body_clip.x1);
        let top_strip = (need_top && top_x1 > top_x0)
            .then(|| PixelRect::new(top_x0, body_clip.y0, top_x1, body_clip.y0 + sticky_h));

        (left_strip, top_strip, clue_px, row_pitch, col_pitch)
    }

    fn render_sticky_clues(
        &mut self,
        puzzle: &Puzzle,
        doc: &PuzzleDoc,
        layout: &PuzzleLayout,
        vp: Viewport,
        prefs: &Preferences,
        body_clip: PixelRect,
    ) {
        let (left_opt, top_opt, clue_px, row_pitch, col_pitch) =
            Self::sticky_clue_strips(puzzle, layout, vp, body_clip);
        if left_opt.is_none() && top_opt.is_none() {
            return;
        }
        let map_pt = |px: f32, py: f32| vp.page_to_screen(px, py, layout.header_h);
        let t = self.theme;

        let mut nbuf = [0u8; 20];
        if let Some(left_strip) = left_opt {
            let sticky_w = left_strip.x1;
            self.fill_rect(left_strip, t.paper, body_clip);
            for (r, clues) in puzzle.row_clues.iter().enumerate() {
                let y0 = map_pt(0.0, (layout.grid_rect.y0 + r as i32 * layout.cell_size) as f32).1.round() as i32;
                let y1 = map_pt(0.0, (layout.grid_rect.y0 + (r + 1) as i32 * layout.cell_size) as f32).1.round() as i32;
                if y1 < left_strip.y0 || y0 > left_strip.y1 {
                    continue;
                }
                if prefs.clue_zebra_bands && (r / 5) % 2 == 1 {
                    self.fill_rect(PixelRect::new(0, y0, sticky_w, y1), t.zebra, left_strip);
                }
                let cy = 0.5 * (y0 + y1) as f32;
                for (i, &val) in clues.iter().rev().enumerate() {
                    let cx = sticky_w as f32 - (i as f32 + 0.58) * row_pitch;
                    self.draw_text_centered(
                        FontFace::CondSemiBold,
                        clue_px,
                        fmt_usize(val as usize, &mut nbuf),
                        cx,
                        cy,
                        t.ink,
                        left_strip,
                    );
                }
                let sep_t = if (r + 1) % 5 == 0 { 2 } else { 1 };
                let sep_ink = if (r + 1) % 5 == 0 { t.ink } else { t.light_rule };
                self.draw_hline(0, sticky_w, y1, sep_t, sep_ink, left_strip);
            }
            if top_opt.is_none() {
                self.draw_hline(0, sticky_w, left_strip.y0, 2, t.ink, body_clip);
            }
            self.draw_vline(sticky_w - 2, left_strip.y0, left_strip.y1, 2, t.ink, body_clip);
        }

        if let Some(top_strip) = top_opt {
            let sticky_h = top_strip.height();
            self.fill_rect(top_strip, t.paper, body_clip);
            for (c, clues) in puzzle.col_clues.iter().enumerate() {
                let x0 = map_pt((layout.grid_rect.x0 + c as i32 * layout.cell_size) as f32, 0.0).0.round() as i32;
                let x1 = map_pt((layout.grid_rect.x0 + (c + 1) as i32 * layout.cell_size) as f32, 0.0).0.round() as i32;
                if x1 < top_strip.x0 || x0 > top_strip.x1 {
                    continue;
                }
                if prefs.clue_zebra_bands && (c / 5) % 2 == 1 {
                    self.fill_rect(
                        PixelRect::new(x0, body_clip.y0, x1, body_clip.y0 + sticky_h),
                        t.zebra,
                        top_strip,
                    );
                }
                let cx = 0.5 * (x0 + x1) as f32;
                for (i, &val) in clues.iter().rev().enumerate() {
                    let cy = (body_clip.y0 + sticky_h) as f32 - (i as f32 + 0.58) * col_pitch;
                    self.draw_text_centered(
                        FontFace::CondSemiBold,
                        clue_px,
                        fmt_usize(val as usize, &mut nbuf),
                        cx,
                        cy,
                        t.ink,
                        top_strip,
                    );
                }
                let sep_t = if (c + 1) % 5 == 0 { 2 } else { 1 };
                let sep_ink = if (c + 1) % 5 == 0 { t.ink } else { t.light_rule };
                self.draw_vline(x1, body_clip.y0, body_clip.y0 + sticky_h, sep_t, sep_ink, top_strip);
            }
            if left_opt.is_none() {
                self.draw_vline(top_strip.x0, body_clip.y0, body_clip.y0 + sticky_h, 2, t.ink, body_clip);
            }
            self.draw_hline(top_strip.x0, top_strip.x1, body_clip.y0 + sticky_h - 2, 2, t.ink, body_clip);
        }

        if let (Some(left_strip), Some(top_strip)) = (left_opt, top_opt) {
            let corner = PixelRect::new(0, body_clip.y0, left_strip.x1, top_strip.y1);
            self.fill_rect(corner, t.paper, body_clip);
            self.stroke_rect(corner, 2, t.ink, body_clip);
            if prefs.mini_preview_corner {
                self.render_mini_preview(puzzle, doc, corner, corner);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_corner_menu(
        &mut self,
        puzzle: &Puzzle,
        doc: &PuzzleDoc,
        meta: &LibraryMeta,
        viewport: Viewport,
        layout: &PuzzleLayout,
        confirm_reset: bool,
        confirm_remove: bool,
        clip: PixelRect,
    ) -> Vec<HitRegion<MenuAction>> {
        let pinned = meta.is_pinned(&puzzle.id);
        let folder_lbl = match meta.folder_of(puzzle) {
            Some(f) => format!("Folder: {}", f),
            None => "Move to Folder...".into(),
        };
        let mut items: Vec<(MenuAction, String)> = vec![
            (MenuAction::BackToIndex, "Back to Library".into()),
            (MenuAction::PuzzleInfo, "Puzzle Info (Title & Meta)".into()),
            (
                MenuAction::TogglePin,
                if pinned {
                    "Unpin Favorite".into()
                } else {
                    "Pin Favorite".into()
                },
            ),
            (MenuAction::MoveToFolder, folder_lbl),
        ];

        if doc.has_trial_marks() {
            items.push((MenuAction::CommitTrial, "Commit Pencil Trial".into()));
            items.push((MenuAction::DiscardTrial, "Discard Pencil Trial".into()));
        } else if doc.trial_active {
            items.push((MenuAction::ToggleTrial, "Exit Pencil Trial".into()));
        } else {
            items.push((MenuAction::ToggleTrial, "Start Pencil Trial".into()));
        }

        items.push((MenuAction::BrushPencilNotes, "Clear Pencil Notes".into()));
        items.push((MenuAction::CheckAnswerKey, "Check Answer Key".into()));
        items.push((MenuAction::RefreshScreen, "Refresh E-Ink Now".into()));
        if viewport.is_zoomed() {
            items.push((MenuAction::ResetZoom, "Reset Zoom (100%)".into()));
        }
        items.push((MenuAction::OpenFrontlight, "Frontlight & Sleep".into()));
        items.push((MenuAction::OpenPreferences, "Settings".into()));
        items.push((
            MenuAction::ClearPage,
            if confirm_reset {
                "Confirm Reset?".into()
            } else {
                "Reset Sheet Progress".into()
            },
        ));
        items.push((
            MenuAction::RemovePuzzle,
            if confirm_remove {
                "Confirm Remove?".into()
            } else {
                "Remove from Library".into()
            },
        ));
        items.push((MenuAction::ExitToKobo, "Exit to Kobo".into()));

        let sw = self.width as i32;
        let sh = self.height as i32;
        let row_h = if self.is_landscape() { 58 } else { 70 };
        let menu_w = 420;
        let menu_h = items.len() as i32 * row_h + 12;
        let x0 = sw - menu_w - 28;
        let y0 = if layout.header_h > 0 {
            layout.header_h + 10
        } else {
            (sh - layout.footer_h - menu_h - 14).max(20)
        };
        let box_rect = PixelRect::from_xywh(x0, y0, menu_w, menu_h);

        let t = self.theme;
        self.fill_rect(box_rect, t.paper, clip);
        self.stroke_rect(box_rect, 3, t.ink, clip);

        let mut hits = Vec::with_capacity(items.len());
        let txt_y_off = row_h / 2 + 9;
        for (i, (act, label)) in items.iter().enumerate() {
            let ry0 = y0 + 6 + i as i32 * row_h;
            let r = PixelRect::from_xywh(x0 + 3, ry0, menu_w - 6, row_h);
            let is_confirm = (*act == MenuAction::RemovePuzzle && confirm_remove)
                || (*act == MenuAction::ClearPage && confirm_reset);
            if is_confirm {
                self.fill_rect(r, t.alert, clip);
            } else if i > 0 {
                self.draw_hline(x0 + 18, x0 + menu_w - 18, ry0, 2, t.light_rule, clip);
            }
            let txt_col = if is_confirm {
                INK_WHITE
            } else if matches!(act, MenuAction::CommitTrial | MenuAction::DiscardTrial) {
                t.trial
            } else {
                t.ink
            };
            let label_px = if self.is_landscape() { 23.0 } else { 25.0 };
            let label_fit =
                self.fit_text_width(FontFace::SemiBold, label_px, label, (menu_w - 48) as f32);
            let label_clip =
                PixelRect::new(x0 + 20, ry0, x0 + menu_w - 16, ry0 + row_h).intersect(clip);
            self.draw_text(
                FontFace::SemiBold,
                label_px,
                &label_fit,
                (x0 + 28) as f32,
                (ry0 + txt_y_off) as f32,
                txt_col,
                label_clip,
            );
            hits.push(HitRegion { rect: r, id: *act });
        }
        hits
    }

    // =========================================================================
    // MULTI-SOURCE ONLINE CATALOG BROWSER (WEBPBN / HANJIE-STAR / NONOGRAM-DB)
    // =========================================================================

    /// Repaints ONLY the Browse Online search bar row (input field, clear `×`, and Search/Import button)
    /// without re-rasterizing the catalog cards or 5-row on-screen keyboard.
    pub fn render_online_search_bar_only(&mut self, query: &BrowseQuery, keyboard_open: bool) {
        let t = self.theme;
        let full = self.full_rect();
        let sw = self.width as i32;
        let landscape = self.is_landscape();
        let hdr_h = if landscape { 70 } else { 76 };
        let src_h = if landscape { 46 } else { 50 };
        let sb_y = hdr_h + 8 + src_h + 10;
        let sb_h = if landscape { 50 } else { 54 };
        let go_w = 152;
        let clr_w = if query.search_text.is_empty() { 0 } else { 56 };
        let sb_x0 = 36;
        let sb_w = sw - 72 - go_w - 12 - clr_w - if clr_w > 0 { 8 } else { 0 };
        let bar_bg = PixelRect::new(0, sb_y - 4, sw, sb_y + sb_h + 4);
        self.fill_rect(bar_bg, t.paper, full);

        let search_box = PixelRect::from_xywh(sb_x0, sb_y, sb_w, sb_h);
        self.stroke_rect(
            search_box,
            if keyboard_open { 3 } else { 2 },
            if keyboard_open { t.accent } else { t.ink },
            full,
        );
        if query.search_text.is_empty() {
            let placeholder = query.source.search_placeholder(keyboard_open);
            self.draw_text(
                FontFace::Regular,
                21.0,
                placeholder,
                (sb_x0 + 18) as f32,
                (sb_y + sb_h / 2 + 8) as f32,
                t.muted,
                search_box,
            );
        } else {
            let shown = if keyboard_open {
                format!("{}|", query.search_text)
            } else {
                query.search_text.clone()
            };
            self.draw_text(
                FontFace::SemiBold,
                23.0,
                &truncate_tail(&shown, if landscape { 84 } else { 56 }),
                (sb_x0 + 18) as f32,
                (sb_y + sb_h / 2 + 9) as f32,
                t.ink,
                search_box,
            );
        }
        if clr_w > 0 {
            let clr_r = PixelRect::from_xywh(search_box.x1 + 8, sb_y, clr_w, sb_h);
            self.stroke_rect(clr_r, 2, t.ink, full);
            self.draw_text_centered(
                FontFace::Bold,
                24.0,
                "×",
                (clr_r.x0 + clr_r.x1) as f32 * 0.5,
                (clr_r.y0 + clr_r.y1) as f32 * 0.5,
                t.ink,
                full,
            );
        }
        let go_r = PixelRect::from_xywh(sw - 36 - go_w, sb_y, go_w, sb_h);
        let go_label = query
            .detect_direct_import()
            .map(|d| d.button_label())
            .unwrap_or("Search");
        self.fill_rect(go_r, t.accent, full);
        self.draw_text_centered(
            FontFace::Bold,
            21.0,
            go_label,
            (go_r.x0 + go_r.x1) as f32 * 0.5,
            (go_r.y0 + go_r.y1) as f32 * 0.5,
            INK_WHITE,
            full,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_online_page(
        &mut self,
        query: &BrowseQuery,
        entries: &[CatalogEntry],
        local_puzzles: &[Puzzle],
        meta: &LibraryMeta,
        total_pages: Option<u32>,
        has_next: bool,
        filters_open: bool,
        keyboard_open: bool,
        keyboard_layer: KeyboardLayer,
        busy: bool,
        status_message: Option<&str>,
    ) -> Vec<HitRegion<OnlineClick>> {
        self.clear_paper();
        let t = self.theme;
        let full = self.full_rect();
        let sw = self.width as i32;
        let sh = self.height as i32;
        let landscape = self.is_landscape();
        let mut hits = Vec::new();

        // 1. Unified hardware top bar
        let hdr_h = if landscape { 70 } else { 76 };
        let mid_y = hdr_h as f32 * 0.5;
        let back_rect = PixelRect::from_xywh(0, 0, 176, hdr_h);
        self.draw_back_chevron(28.0, mid_y, t.ink, full);
        self.draw_text(FontFace::SemiBold, 27.0, "Back", 48.0, mid_y + 10.0, t.ink, full);
        hits.push(HitRegion {
            rect: back_rect,
            id: OnlineClick::Back,
        });

        self.draw_text_centered(
            FontFace::Bold,
            30.0,
            "Browse Online",
            sw as f32 * 0.5,
            mid_y,
            t.ink,
            full,
        );

        let filt_btn = PixelRect::from_xywh(sw - 186, (hdr_h - 46) / 2, 150, 46);
        if filters_open {
            self.fill_rect(filt_btn, t.seg_active, full);
        } else {
            self.stroke_rect(filt_btn, 2, t.ink, full);
        }
        self.draw_text_centered(
            FontFace::SemiBold,
            21.0,
            if filters_open { "Hide Filters" } else { "Filters" },
            (filt_btn.x0 + filt_btn.x1) as f32 * 0.5,
            (filt_btn.y0 + filt_btn.y1) as f32 * 0.5,
            if filters_open { INK_WHITE } else { t.ink },
            full,
        );
        hits.push(HitRegion {
            rect: filt_btn,
            id: OnlineClick::ToggleFilters,
        });

        self.draw_text_right(
            FontFace::Medium,
            20.0,
            &format!("{} saved", local_puzzles.len()),
            sw as f32 - 204.0,
            mid_y + 8.0,
            t.muted,
            full,
        );

        self.draw_hline(0, sw, hdr_h - 2, 2, t.ink, full);

        // 2. 3-Source Switcher (WebPBN / Hanjie-Star / Nonogram-DB) with accent underline
        let src_y = hdr_h + 8;
        let src_h = if landscape { 46 } else { 50 };
        let src_x0 = 36;
        let src_total_w = sw - 72;
        let src_w = src_total_w / 3;
        for (i, &src) in OnlineSource::ALL.iter().enumerate() {
            let x0 = src_x0 + i as i32 * src_w;
            let w = if i == 2 {
                (src_x0 + src_total_w) - x0
            } else {
                src_w + 1
            };
            let r = PixelRect::from_xywh(x0, src_y, w, src_h);
            let selected = src == query.source;
            if selected {
                self.fill_rect(r, t.seg_active, full);
                if t.accent != t.seg_active {
                    self.fill_rect(PixelRect::new(r.x0, r.y1 - 5, r.x1, r.y1), t.accent, full);
                }
            } else {
                self.stroke_rect(r, 2, t.ink, full);
            }
            self.draw_text_centered(
                FontFace::Bold,
                22.0,
                src.tab_label(),
                (r.x0 + r.x1) as f32 * 0.5,
                (r.y0 + r.y1) as f32 * 0.5 - if selected && t.accent != t.seg_active { 1.5 } else { 0.0 },
                if selected { INK_WHITE } else { t.ink },
                full,
            );
            hits.push(HitRegion {
                rect: r,
                id: OnlineClick::SelectSource(src),
            });
        }

        // 3. Search / Author / ID / URL bar
        let sb_y = src_y + src_h + 10;
        let sb_h = if landscape { 50 } else { 54 };
        let go_w = 152;
        let clr_w = if query.search_text.is_empty() { 0 } else { 56 };
        let sb_x0 = 36;
        let sb_w = sw - 72 - go_w - 12 - clr_w - if clr_w > 0 { 8 } else { 0 };
        let search_box = PixelRect::from_xywh(sb_x0, sb_y, sb_w, sb_h);
        self.stroke_rect(
            search_box,
            if keyboard_open { 3 } else { 2 },
            if keyboard_open { t.accent } else { t.ink },
            full,
        );

        if query.search_text.is_empty() {
            let placeholder = query.source.search_placeholder(keyboard_open);
            self.draw_text(
                FontFace::Regular,
                21.0,
                placeholder,
                (sb_x0 + 18) as f32,
                (sb_y + sb_h / 2 + 8) as f32,
                t.muted,
                search_box,
            );
        } else {
            let shown = if keyboard_open {
                format!("{}|", query.search_text)
            } else {
                query.search_text.clone()
            };
            self.draw_text(
                FontFace::SemiBold,
                23.0,
                &truncate_tail(&shown, if landscape { 84 } else { 56 }),
                (sb_x0 + 18) as f32,
                (sb_y + sb_h / 2 + 9) as f32,
                t.ink,
                search_box,
            );
        }
        hits.push(HitRegion {
            rect: search_box,
            id: OnlineClick::FocusSearch,
        });

        if clr_w > 0 {
            let clr_r = PixelRect::from_xywh(search_box.x1 + 8, sb_y, clr_w, sb_h);
            self.stroke_rect(clr_r, 2, t.ink, full);
            self.draw_text_centered(
                FontFace::Bold,
                24.0,
                "×",
                (clr_r.x0 + clr_r.x1) as f32 * 0.5,
                (clr_r.y0 + clr_r.y1) as f32 * 0.5,
                t.ink,
                full,
            );
            hits.push(HitRegion {
                rect: clr_r,
                id: OnlineClick::ClearSearch,
            });
        }

        let go_r = PixelRect::from_xywh(sw - 36 - go_w, sb_y, go_w, sb_h);
        let go_label = query
            .detect_direct_import()
            .map(|d| d.button_label())
            .unwrap_or("Search");
        self.fill_rect(go_r, t.accent, full);
        self.draw_text_centered(
            FontFace::Bold,
            21.0,
            go_label,
            (go_r.x0 + go_r.x1) as f32 * 0.5,
            (go_r.y0 + go_r.y1) as f32 * 0.5,
            INK_WHITE,
            full,
        );
        hits.push(HitRegion {
            rect: go_r,
            id: OnlineClick::SubmitSearch,
        });

        // 4. Compact filter summary strip OR source-native Filter Panel
        let filt_top = sb_y + sb_h + 10;
        let list_top = if filters_open {
            self.render_online_filters(query, filt_top, &mut hits, full)
        } else {
            let strip = PixelRect::from_xywh(36, filt_top, sw - 72, 38);
            self.fill_rect(strip, t.zebra, full);
            self.stroke_rect(strip, 1, t.light_rule, full);
            let mut summary = query.summary_line();
            if query.spoiler_free {
                summary.push_str("  |  Titles Hidden");
            }
            if let Some(lbl) = query.solved_filter.summary_label() {
                summary.push_str("  |  ");
                summary.push_str(lbl);
            }
            self.draw_text(
                FontFace::Medium,
                19.0,
                &summary,
                52.0,
                (strip.y0 + 26) as f32,
                t.ink,
                strip,
            );
            hits.push(HitRegion {
                rect: strip,
                id: OnlineClick::ToggleFilters,
            });
            strip.y1 + 10
        };

        // 5. Determine bottom limit (keyboard or pagination bar + optional status bar)
        let status_h = if status_message.is_some() { 48 } else { 0 };
        let kb_top = self.keyboard_top_y();
        let bottom_limit = if keyboard_open {
            kb_top - 6 - status_h
        } else {
            sh - 82 - status_h
        };

        // 6. Render live catalog rows (1-column in Portrait, crisp 2-column grid in Landscape!)
        let visible_entries: Vec<(usize, &CatalogEntry)> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| query.solved_filter.matches(meta.is_solved(e.canonical_id())))
            .collect();

        let list_clip = PixelRect::new(0, list_top, sw, bottom_limit);
        if visible_entries.is_empty() {
            let empty_msg = if busy {
                format!("Searching {}...", query.source.host_label())
            } else if !entries.is_empty() {
                match query.solved_filter {
                    crate::online::SolvedFilter::Unsolved => format!(
                        "Every puzzle on this {} page is already solved — try Next Page.",
                        query.source.short_name()
                    ),
                    crate::online::SolvedFilter::SolvedOnly => format!(
                        "No solved puzzles on this {} page — try Next Page or Stats -> History.",
                        query.source.short_name()
                    ),
                    crate::online::SolvedFilter::Any => {
                        "No puzzles matched these filters. Try broadening size, tag, or search terms."
                            .into()
                    }
                }
            } else if query.solved_filter == crate::online::SolvedFilter::SolvedOnly {
                "No solved puzzles matched here — you can also browse all solves in Stats -> History."
                    .into()
            } else {
                "No puzzles matched these filters. Try broadening size, tag, or search terms."
                    .into()
            };
            self.draw_text_centered(
                FontFace::Medium,
                22.0,
                &empty_msg,
                sw as f32 * 0.5,
                ((list_top + bottom_limit) / 2) as f32,
                t.muted,
                list_clip,
            );
        } else if landscape {
            // Dedicated Landscape 2-column catalog grid (`1680 × 1264`)
            let margin = 36;
            let gutter = 36;
            let col_w = (sw - margin * 2 - gutter) / 2;
            let row_h = 92;
            let max_rows = ((bottom_limit - list_top) / row_h).max(0) as usize;
            let max_items = max_rows * 2;
            let div_x = margin + col_w + gutter / 2;
            if max_rows > 0 && visible_entries.len() > 1 {
                self.draw_vline(div_x, list_top + 6, (list_top + max_rows as i32 * row_h).min(bottom_limit) - 6, 1, t.light_rule, list_clip);
            }
            for (i, &(orig_idx, entry)) in visible_entries.iter().take(max_items).enumerate() {
                let col = (i % 2) as i32;
                let row = (i / 2) as i32;
                let x0 = margin + col * (col_w + gutter);
                let y0 = list_top + row * row_h;
                if row > 0 {
                    self.draw_hline(x0, x0 + col_w, y0, 1, t.light_rule, list_clip);
                }
                self.draw_online_entry_row(
                    x0,
                    y0,
                    col_w,
                    row_h,
                    orig_idx,
                    entry,
                    query,
                    local_puzzles,
                    meta,
                    busy,
                    true,
                    &mut hits,
                    list_clip,
                );
            }
        } else {
            let row_h = 84;
            let max_rows = ((bottom_limit - list_top) / row_h).max(0) as usize;
            for (row_i, &(orig_idx, entry)) in visible_entries.iter().take(max_rows).enumerate() {
                let y0 = list_top + row_i as i32 * row_h;
                if row_i > 0 {
                    self.draw_hline(36, sw - 36, y0, 1, t.light_rule, list_clip);
                }
                self.draw_online_entry_row(
                    36,
                    y0,
                    sw - 72,
                    row_h,
                    orig_idx,
                    entry,
                    query,
                    local_puzzles,
                    meta,
                    busy,
                    false,
                    &mut hits,
                    list_clip,
                );
            }
        }

        // 7. Status banner right above bottom bar / keyboard
        if let Some(msg) = status_message {
            let sy = bottom_limit + 4;
            let bar = PixelRect::from_xywh(36, sy, sw - 72, 40);
            if busy {
                self.stroke_rect(bar, 2, t.ink, full);
            } else {
                let is_err = msg.contains("Could not")
                    || msg.contains("error")
                    || msg.contains("failed")
                    || msg.contains("unavailable")
                    || msg.contains("Invalid")
                    || msg.contains("Missing")
                    || msg.contains("Malformed")
                    || msg.contains("not found")
                    || msg.contains("Multi-color")
                    || msg.contains("Requires lookahead")
                    || msg.contains("No Hanjie-Star");
                self.fill_rect(bar, if is_err { t.alert } else { t.seg_active }, full);
            }
            let msg_fit = self.fit_text_width(
                FontFace::SemiBold,
                20.0,
                msg,
                (bar.width() - 28).max(80) as f32,
            );
            let bar_clip = PixelRect::new(bar.x0 + 12, bar.y0, bar.x1 - 12, bar.y1).intersect(full);
            self.draw_text_centered(
                FontFace::SemiBold,
                20.0,
                &msg_fit,
                sw as f32 * 0.5,
                (bar.y0 + bar.y1) as f32 * 0.5,
                if busy { t.ink } else { INK_WHITE },
                bar_clip,
            );
        }

        // 8. Either built-in E-Ink On-Screen Keyboard OR pagination + Get Page footer
        if keyboard_open {
            self.render_keyboard(
                kb_top,
                true,
                keyboard_layer,
                go_label,
                OnlineClick::KeyChar,
                OnlineClick::ClearSearch,
                OnlineClick::ToggleShift,
                Some(OnlineClick::ToggleSymbols),
                OnlineClick::KeyBackspace,
                OnlineClick::KeyHideKeyboard,
                OnlineClick::SubmitSearch,
                &mut hits,
                full,
            );
        } else {
            let bar_y = sh - 82;
            self.draw_hline(36, sw - 36, bar_y, 2, t.ink, full);

            let can_prev = query.page > 0 && !busy;
            let prev_r = PixelRect::from_xywh(36, bar_y + 15, 164, 52);
            self.stroke_rect(
                prev_r,
                if can_prev { 2 } else { 1 },
                if can_prev { t.ink } else { t.light_rule },
                full,
            );
            self.draw_text_centered(
                FontFace::SemiBold,
                21.0,
                "Prev Page",
                (prev_r.x0 + prev_r.x1) as f32 * 0.5,
                (prev_r.y0 + prev_r.y1) as f32 * 0.5,
                if can_prev { t.ink } else { t.light_rule },
                full,
            );
            if can_prev {
                hits.push(HitRegion {
                    rect: prev_r,
                    id: OnlineClick::PrevPage,
                });
            }

            let page_lbl = match total_pages {
                Some(tp) => format!("{}  Page {} / {}", query.source.short_name(), query.page + 1, tp),
                None => format!("{}  Page {}", query.source.short_name(), query.page + 1),
            };
            self.draw_text_centered(
                FontFace::Medium,
                21.0,
                &page_lbl,
                sw as f32 * if landscape { 0.44 } else { 0.39 },
                (bar_y + 41) as f32,
                t.ink,
                full,
            );

            let unseen_count = entries
                .iter()
                .filter(|e| query.solved_filter.matches(meta.is_solved(e.canonical_id())))
                .filter(|e| !local_puzzles.iter().any(|p| p.id == e.canonical_id()))
                .count();
            let batch_r = PixelRect::from_xywh(sw - 446, bar_y + 15, 224, 52);
            let can_batch = unseen_count > 0 && !busy;
            if can_batch {
                self.fill_rect(batch_r, t.accent, full);
            } else {
                self.stroke_rect(batch_r, 1, t.light_rule, full);
            }
            self.draw_text_centered(
                FontFace::Bold,
                20.0,
                &if unseen_count > 0 {
                    format!("Get All ({})", unseen_count)
                } else {
                    "Page Saved".into()
                },
                (batch_r.x0 + batch_r.x1) as f32 * 0.5,
                (batch_r.y0 + batch_r.y1) as f32 * 0.5,
                if can_batch { INK_WHITE } else { t.light_rule },
                full,
            );
            if can_batch {
                hits.push(HitRegion {
                    rect: batch_r,
                    id: OnlineClick::GetAllOnPage,
                });
            }

            let can_next = has_next && !busy;
            let next_r = PixelRect::from_xywh(sw - 200, bar_y + 15, 164, 52);
            self.stroke_rect(
                next_r,
                if can_next { 2 } else { 1 },
                if can_next { t.ink } else { t.light_rule },
                full,
            );
            self.draw_text_centered(
                FontFace::SemiBold,
                21.0,
                "Next Page",
                (next_r.x0 + next_r.x1) as f32 * 0.5,
                (next_r.y0 + next_r.y1) as f32 * 0.5,
                if can_next { t.ink } else { t.light_rule },
                full,
            );
            if can_next {
                hits.push(HitRegion {
                    rect: next_r,
                    id: OnlineClick::NextPage,
                });
            }
        }

        hits
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_online_entry_row(
        &mut self,
        x0: i32,
        y0: i32,
        w: i32,
        row_h: i32,
        orig_idx: usize,
        entry: &CatalogEntry,
        query: &BrowseQuery,
        local_puzzles: &[Puzzle],
        meta: &LibraryMeta,
        busy: bool,
        compact_col: bool,
        hits: &mut Vec<HitRegion<OnlineClick>>,
        list_clip: PixelRect,
    ) {
        let t = self.theme;
        let canon_id = entry.canonical_id();
        let local_idx = local_puzzles.iter().position(|p| p.id == canon_id);
        let ever_solved = meta.is_solved(canon_id);

        let id_x = (x0 + 4) as f32;
        let base_title_off = match entry.source {
            OnlineSource::WebPbn => 112.0f32,
            OnlineSource::HanjieStar => 66.0f32,
            OnlineSource::NonogramDb => 88.0f32,
        };

        if entry.source == OnlineSource::WebPbn {
            self.draw_text(
                FontFace::Bold,
                22.0,
                &entry.display_id,
                id_x,
                (y0 + 35) as f32,
                t.ink,
                list_clip,
            );
        } else {
            let tag_w = if entry.source == OnlineSource::HanjieStar { 48 } else { 70 };
            let tag_r = PixelRect::from_xywh(x0 + 4, y0 + 13, tag_w, 28);
            self.stroke_rect(tag_r, 2, t.ink, list_clip);
            self.draw_text_centered(
                FontFace::Bold,
                16.0,
                &entry.display_id,
                (tag_r.x0 + tag_r.x1) as f32 * 0.5,
                (tag_r.y0 + tag_r.y1) as f32 * 0.5,
                t.ink,
                list_clip,
            );
        }

        let mut title_x = x0 as f32 + base_title_off;
        if ever_solved {
            let bx = title_x as i32;
            let badge = PixelRect::from_xywh(bx, y0 + 13, 82, 26);
            self.fill_rect(badge, t.accent, list_clip);
            self.draw_text_centered(
                FontFace::Bold,
                15.0,
                "SOLVED",
                (badge.x0 + badge.x1) as f32 * 0.5,
                (badge.y0 + badge.y1) as f32 * 0.5,
                INK_WHITE,
                list_clip,
            );
            title_x += 92.0;
        }

        let btn_w = if compact_col { 126 } else { 136 };
        let text_right = x0 + w - btn_w - 14;
        let title_clip = PixelRect::new(x0, y0, text_right, y0 + row_h).intersect(list_clip);
        let display_title = if query.spoiler_free {
            self.fit_text_width(
                FontFace::SemiBold,
                22.0,
                "(Title hidden — spoiler-free)",
                (text_right as f32 - title_x).max(40.0),
            )
        } else {
            self.fit_text_width(
                FontFace::SemiBold,
                22.0,
                &entry.title,
                (text_right as f32 - title_x).max(40.0),
            )
        };
        self.draw_text(
            FontFace::SemiBold,
            22.0,
            &display_title,
            title_x,
            (y0 + 35) as f32,
            if query.spoiler_free { t.muted } else { t.ink },
            title_clip,
        );

        // Line 2: Dimensions | Ratings | Author | Source Metadata
        let mut meta_parts = Vec::new();
        if entry.width > 0 && entry.height > 0 {
            meta_parts.push(format!("{}×{}", entry.width, entry.height));
        }
        if let Some(q) = entry.quality {
            meta_parts.push(format!("Qual {:.2}/5", q));
        }
        if entry.source == OnlineSource::WebPbn {
            if let Some(d) = entry.difficulty {
                meta_parts.push(format!("Diff {:.2}/5", d));
            }
        }
        if !entry.author.is_empty() && entry.source != OnlineSource::NonogramDb {
            meta_parts.push(entry.author.clone());
        }
        if !entry.extra_meta.is_empty() {
            meta_parts.push(entry.extra_meta.clone());
        }
        let meta_line = self.fit_text_width(
            FontFace::Regular,
            18.0,
            &meta_parts.join("  |  "),
            (text_right as f32 - id_x).max(40.0),
        );
        self.draw_text(
            FontFace::Regular,
            18.0,
            &meta_line,
            id_x,
            (y0 + row_h - 19) as f32,
            t.muted,
            title_clip,
        );

        // Right action button: [ Open ] if saved offline, else [ Get ] / [ Get Again ]
        let btn = PixelRect::from_xywh(x0 + w - btn_w, y0 + (row_h - 48) / 2, btn_w, 48);
        if let Some(lidx) = local_idx {
            self.fill_rect(btn, t.accent, list_clip);
            self.draw_text_centered(
                FontFace::Bold,
                20.0,
                "Open",
                (btn.x0 + btn.x1) as f32 * 0.5,
                (btn.y0 + btn.y1) as f32 * 0.5,
                INK_WHITE,
                list_clip,
            );
            hits.push(HitRegion {
                rect: btn,
                id: OnlineClick::OpenDownloaded(lidx),
            });
        } else {
            self.stroke_rect(btn, 2, if busy { t.muted } else { t.ink }, list_clip);
            self.draw_text_centered(
                FontFace::SemiBold,
                19.0,
                if busy {
                    "..."
                } else if ever_solved {
                    "Get Again"
                } else {
                    "Get"
                },
                (btn.x0 + btn.x1) as f32 * 0.5,
                (btn.y0 + btn.y1) as f32 * 0.5,
                if busy { t.muted } else { t.ink },
                list_clip,
            );
            if !busy {
                hits.push(HitRegion {
                    rect: btn,
                    id: OnlineClick::GetPuzzle(orig_idx),
                });
            }
        }
    }

    fn render_online_filters(
        &mut self,
        q: &BrowseQuery,
        mut y: i32,
        hits: &mut Vec<HitRegion<OnlineClick>>,
        clip: PixelRect,
    ) -> i32 {
        let panel_top = y;
        y += 14;

        match q.source {
            OnlineSource::WebPbn => {
                y = self.draw_online_seg(
                    y,
                    "Size",
                    &SizeFilter::ALL
                        .iter()
                        .map(|&s| (s.label(), s == q.size, OnlineClick::SetSize(s)))
                        .collect::<Vec<_>>(),
                    hits,
                    clip,
                );
                y = self.draw_online_seg(
                    y,
                    "Min Quality",
                    &QualityFilter::ALL
                        .iter()
                        .map(|&m| (m.label(), m == q.min_quality, OnlineClick::SetQuality(m)))
                        .collect::<Vec<_>>(),
                    hits,
                    clip,
                );
                y = self.draw_online_seg(
                    y,
                    "Difficulty",
                    &DifficultyFilter::ALL
                        .iter()
                        .map(|&d| (d.label(), d == q.difficulty, OnlineClick::SetDifficulty(d)))
                        .collect::<Vec<_>>(),
                    hits,
                    clip,
                );
                y = self.draw_online_seg(
                    y,
                    "Sort By",
                    &SortOrder::ALL
                        .iter()
                        .map(|&s| (s.label(), s == q.sort, OnlineClick::SetSort(s)))
                        .collect::<Vec<_>>(),
                    hits,
                    clip,
                );
            }
            OnlineSource::HanjieStar => {
                y = self.draw_online_seg(
                    y,
                    "Size",
                    &SizeFilter::ALL
                        .iter()
                        .map(|&s| (s.label(), s == q.size, OnlineClick::SetSize(s)))
                        .collect::<Vec<_>>(),
                    hits,
                    clip,
                );
                y = self.draw_online_seg(
                    y,
                    "Topic Tag",
                    &HanjieTag::ROW_1
                        .iter()
                        .map(|&t| (t.label(), t == q.hanjie_tag, OnlineClick::SetHanjieTag(t)))
                        .collect::<Vec<_>>(),
                    hits,
                    clip,
                );
                y = self.draw_online_seg(
                    y - 4,
                    "",
                    &HanjieTag::ROW_2
                        .iter()
                        .map(|&t| (t.label(), t == q.hanjie_tag, OnlineClick::SetHanjieTag(t)))
                        .collect::<Vec<_>>(),
                    hits,
                    clip,
                );
                y = self.draw_online_seg(
                    y,
                    "Sort By",
                    &HanjieSort::ALL
                        .iter()
                        .map(|&s| (s.label(), s == q.hanjie_sort, OnlineClick::SetHanjieSort(s)))
                        .collect::<Vec<_>>(),
                    hits,
                    clip,
                );
            }
            OnlineSource::NonogramDb => {
                y = self.draw_online_seg(
                    y,
                    "Collection",
                    &NonDbCollection::ALL
                        .iter()
                        .map(|&c| {
                            (
                                c.label(),
                                c == q.nondb_collection,
                                OnlineClick::SetNonDbCollection(c),
                            )
                        })
                        .collect::<Vec<_>>(),
                    hits,
                    clip,
                );
                y = self.draw_online_seg(
                    y,
                    "Sort By",
                    &NonDbSort::ALL
                        .iter()
                        .map(|&s| (s.label(), s == q.nondb_sort, OnlineClick::SetNonDbSort(s)))
                        .collect::<Vec<_>>(),
                    hits,
                    clip,
                );
                self.draw_text(
                    FontFace::Regular,
                    19.0,
                    "Direct URL: enter any https://.../*.non URL into Search to import directly.",
                    54.0,
                    (y + 20) as f32,
                    self.theme.muted,
                    clip,
                );
                y += 38;
            }
        }

        let t = self.theme;
        // Three compact toggles + Reset / Apply row
        let row_y = y + 6;
        let logic_r = PixelRect::from_xywh(52, row_y, 240, 48);
        if q.line_logic_only {
            self.fill_rect(logic_r, t.accent, clip);
        } else {
            self.stroke_rect(logic_r, 2, t.ink, clip);
        }
        self.draw_text_centered(
            FontFace::SemiBold,
            19.0,
            if q.line_logic_only { "Line-Logic: ON" } else { "Line-Logic: OFF" },
            (logic_r.x0 + logic_r.x1) as f32 * 0.5,
            (logic_r.y0 + logic_r.y1) as f32 * 0.5,
            if q.line_logic_only { INK_WHITE } else { t.ink },
            clip,
        );
        hits.push(HitRegion {
            rect: logic_r,
            id: OnlineClick::ToggleLineLogic,
        });

        let spoil_r = PixelRect::from_xywh(304, row_y, 224, 48);
        if q.spoiler_free {
            self.fill_rect(spoil_r, t.accent, clip);
        } else {
            self.stroke_rect(spoil_r, 2, t.ink, clip);
        }
        self.draw_text_centered(
            FontFace::SemiBold,
            19.0,
            if q.spoiler_free { "Hide Titles: ON" } else { "Hide Titles: OFF" },
            (spoil_r.x0 + spoil_r.x1) as f32 * 0.5,
            (spoil_r.y0 + spoil_r.y1) as f32 * 0.5,
            if q.spoiler_free { INK_WHITE } else { t.ink },
            clip,
        );
        hits.push(HitRegion {
            rect: spoil_r,
            id: OnlineClick::ToggleSpoilerFree,
        });

        let hide_s_r = PixelRect::from_xywh(540, row_y, 260, 48);
        let sf_active = q.solved_filter != crate::online::SolvedFilter::Any;
        if sf_active {
            self.fill_rect(hide_s_r, t.accent, clip);
        } else {
            self.stroke_rect(hide_s_r, 2, t.ink, clip);
        }
        self.draw_text_centered(
            FontFace::SemiBold,
            19.0,
            q.solved_filter.button_label(),
            (hide_s_r.x0 + hide_s_r.x1) as f32 * 0.5,
            (hide_s_r.y0 + hide_s_r.y1) as f32 * 0.5,
            if sf_active { INK_WHITE } else { t.ink },
            clip,
        );
        hits.push(HitRegion {
            rect: hide_s_r,
            id: OnlineClick::CycleSolvedFilter,
        });

        let sw = self.width as i32;
        let reset_r = PixelRect::from_xywh(sw - 394, row_y, 136, 48);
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
            id: OnlineClick::ResetFilters,
        });

        let apply_r = PixelRect::from_xywh(sw - 246, row_y, 194, 48);
        self.fill_rect(apply_r, t.accent, clip);
        self.draw_text_centered(
            FontFace::Bold,
            20.0,
            "Apply Filters",
            (apply_r.x0 + apply_r.x1) as f32 * 0.5,
            (apply_r.y0 + apply_r.y1) as f32 * 0.5,
            INK_WHITE,
            clip,
        );
        hits.push(HitRegion {
            rect: apply_r,
            id: OnlineClick::ApplyFilters,
        });

        let panel_bottom = row_y + 62;
        self.stroke_rect(
            PixelRect::new(36, panel_top, sw - 36, panel_bottom),
            2,
            t.ink,
            clip,
        );
        panel_bottom + 10
    }

    fn draw_online_seg(
        &mut self,
        y: i32,
        label: &str,
        options: &[(&str, bool, OnlineClick)],
        hits: &mut Vec<HitRegion<OnlineClick>>,
        clip: PixelRect,
    ) -> i32 {
        let t = self.theme;
        let sw = self.width as i32;
        let lbl_w = 152;
        let x0 = 52 + lbl_w;
        let total_w = sw - x0 - 52;
        let row_h = if self.is_landscape() { 40 } else { 46 };
        let row_gap = if self.is_landscape() { 10 } else { 14 };
        let n = options.len().max(1) as i32;
        let seg_w = total_w / n;
        let font_sz = if options.len() >= 7 { 18.0 } else { 19.0 };

        if !label.is_empty() {
            self.draw_text(
                FontFace::SemiBold,
                21.0,
                label,
                54.0,
                (y + row_h / 2 + 8) as f32,
                t.ink,
                clip,
            );
        }
        for (i, &(txt, sel, click)) in options.iter().enumerate() {
            let sx = x0 + i as i32 * seg_w;
            let sw_btn = if i + 1 == options.len() {
                (x0 + total_w) - sx
            } else {
                seg_w + 1
            };
            let r = PixelRect::from_xywh(sx, y, sw_btn, row_h);
            if sel {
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
                if sel { INK_WHITE } else { t.ink },
                clip,
            );
            hits.push(HitRegion { rect: r, id: click });
        }
        y + row_h + row_gap
    }

    pub(crate) fn keyboard_top_y(&self) -> i32 {
        let key_h = if self.is_landscape() { 72 } else { 88 };
        let gap = 10;
        let kb_h = 18 + 5 * key_h + 4 * gap + 18;
        self.height as i32 - kb_h
    }

    /// Unified high-contrast E-Ink stylus keyboard shared across Online Search, Local Search, and Folders.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_keyboard<T: Clone>(
        &mut self,
        top_y: i32,
        url_mode: bool,
        layer: KeyboardLayer,
        submit_lbl: &str,
        on_char: impl Fn(char) -> T,
        on_clear: T,
        on_shift: T,
        on_symbols: Option<T>,
        on_bksp: T,
        on_hide: T,
        on_submit: T,
        hits: &mut Vec<HitRegion<T>>,
        clip: PixelRect,
    ) {
        let t = self.theme;
        let sw = self.width as i32;
        let sh = self.height as i32;
        self.fill_rect(PixelRect::new(0, top_y, sw, sh), t.paper, clip);
        self.draw_hline(0, sw, top_y, 3, t.ink, clip);

        let effective_layer = if on_symbols.is_none() && layer == KeyboardLayer::Symbols {
            KeyboardLayer::Lower
        } else {
            layer
        };

        let rows: [[char; 10]; 4] = match effective_layer {
            KeyboardLayer::Symbols => [
                ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0'],
                [':', '/', '.', '-', '_', '?', '=', '&', '#', '@'],
                ['+', '~', '%', '!', '\'', '(', ')', '[', ']', '*'],
                [',', ';', '"', '$', '^', '|', '\\', '<', '>', '`'],
            ],
            KeyboardLayer::Lower if url_mode => [
                ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0'],
                ['q', 'w', 'e', 'r', 't', 'y', 'u', 'i', 'o', 'p'],
                ['a', 's', 'd', 'f', 'g', 'h', 'j', 'k', 'l', '@'],
                ['z', 'x', 'c', 'v', 'b', 'n', 'm', '.', '/', ':'],
            ],
            KeyboardLayer::Upper if url_mode => [
                ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0'],
                ['Q', 'W', 'E', 'R', 'T', 'Y', 'U', 'I', 'O', 'P'],
                ['A', 'S', 'D', 'F', 'G', 'H', 'J', 'K', 'L', '@'],
                ['Z', 'X', 'C', 'V', 'B', 'N', 'M', '.', '/', ':'],
            ],
            KeyboardLayer::Lower => [
                ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0'],
                ['q', 'w', 'e', 'r', 't', 'y', 'u', 'i', 'o', 'p'],
                ['a', 's', 'd', 'f', 'g', 'h', 'j', 'k', 'l', '-'],
                ['z', 'x', 'c', 'v', 'b', 'n', 'm', '_', '#', '.'],
            ],
            KeyboardLayer::Upper => [
                ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0'],
                ['Q', 'W', 'E', 'R', 'T', 'Y', 'U', 'I', 'O', 'P'],
                ['A', 'S', 'D', 'F', 'G', 'H', 'J', 'K', 'L', '-'],
                ['Z', 'X', 'C', 'V', 'B', 'N', 'M', '_', '#', '.'],
            ],
        };
        let margin = if self.is_landscape() { 48 } else { 24 };
        let gap = 10;
        let key_h = if self.is_landscape() { 72 } else { 88 };
        let key_w = (sw - margin * 2 - gap * 9) / 10;

        for (ri, chars) in rows.iter().enumerate() {
            let y0 = top_y + 18 + ri as i32 * (key_h + gap);
            for (ci, &ch) in chars.iter().enumerate() {
                let x0 = margin + ci as i32 * (key_w + gap);
                let r = PixelRect::from_xywh(x0, y0, key_w, key_h);
                self.stroke_rect(r, 2, t.ink, clip);
                self.draw_text_centered(
                    FontFace::SemiBold,
                    if self.is_landscape() { 27.0 } else { 30.0 },
                    &ch.to_string(),
                    (r.x0 + r.x1) as f32 * 0.5,
                    (r.y0 + r.y1) as f32 * 0.5,
                    t.ink,
                    clip,
                );
                hits.push(HitRegion {
                    rect: r,
                    id: on_char(ch),
                });
            }
        }

        // Bottom control row: Clear | A/a | [#?=-] | Space | Bksp | Hide | Submit
        let y5 = top_y + 18 + 4 * (key_h + gap);
        let total_kb_w = 10 * key_w + 9 * gap;
        let shift_active = effective_layer == KeyboardLayer::Upper;
        let sym_active = effective_layer == KeyboardLayer::Symbols;
        let shift_lbl = if shift_active { "ABC" } else { "A/a" };

        let mut controls: Vec<(&str, i32, Option<Rgb>, T)> = Vec::with_capacity(7);
        if let Some(sym_id) = on_symbols {
            let clear_w = 124;
            let shift_w = 104;
            let sym_w = 126;
            let bksp_w = 134;
            let hide_w = 118;
            let submit_w = 216;
            let fixed_w = clear_w + shift_w + sym_w + bksp_w + hide_w + submit_w + 6 * gap;
            let space_w = (total_kb_w - fixed_w).max(180);
            controls.push(("Clear", clear_w, None, on_clear));
            controls.push((shift_lbl, shift_w, shift_active.then_some(t.seg_active), on_shift));
            controls.push((
                if sym_active { "abc" } else { "#?=-" },
                sym_w,
                sym_active.then_some(t.seg_active),
                sym_id,
            ));
            controls.push(("Space", space_w, None, on_char(' ')));
            controls.push(("Bksp", bksp_w, None, on_bksp));
            controls.push(("Hide", hide_w, None, on_hide));
            controls.push((submit_lbl, submit_w, Some(t.accent), on_submit));
        } else {
            let clear_w = 136;
            let shift_w = 116;
            let bksp_w = 152;
            let hide_w = 136;
            let submit_w = 224;
            let fixed_w = clear_w + shift_w + bksp_w + hide_w + submit_w + 5 * gap;
            let space_w = (total_kb_w - fixed_w).max(200);
            controls.push(("Clear", clear_w, None, on_clear));
            controls.push((shift_lbl, shift_w, shift_active.then_some(t.seg_active), on_shift));
            controls.push(("Space", space_w, None, on_char(' ')));
            controls.push(("Bksp", bksp_w, None, on_bksp));
            controls.push(("Hide", hide_w, None, on_hide));
            controls.push((submit_lbl, submit_w, Some(t.accent), on_submit));
        }

        let mut cx = margin;
        for (lbl, w, fill_bg, id) in controls {
            let r = PixelRect::from_xywh(cx, y5, w, key_h);
            if let Some(bg) = fill_bg {
                self.fill_rect(r, bg, clip);
            } else {
                self.stroke_rect(r, 2, t.ink, clip);
            }
            self.draw_text_centered(
                FontFace::Bold,
                23.0,
                lbl,
                (r.x0 + r.x1) as f32 * 0.5,
                (r.y0 + r.y1) as f32 * 0.5,
                if fill_bg.is_some() { INK_WHITE } else { t.ink },
                clip,
            );
            hits.push(HitRegion { rect: r, id });
            cx += w + gap;
        }
    }

    pub(crate) fn draw_back_chevron(&mut self, x: f32, cy: f32, ink: Rgb, clip: PixelRect) {
        self.draw_aa_segment(x + 9.0, cy - 9.0, x, cy, 2.4, ink, clip);
        self.draw_aa_segment(x, cy, x + 9.0, cy + 9.0, 2.4, ink, clip);
    }

    pub(crate) fn draw_difficulty_bars(&mut self, difficulty: u8, x0: i32, y0: i32, clip: PixelRect) {
        let t = self.theme;
        for d in 0..5u8 {
            let sq = PixelRect::from_xywh(x0 + d as i32 * 14, y0, 10, 12);
            if d < difficulty {
                self.fill_rect(sq, t.ink, clip);
            } else {
                self.stroke_rect(sq, 1, t.muted, clip);
            }
        }
    }

    pub(crate) fn draw_empty_grid_motif(&mut self, rect: PixelRect, clip: PixelRect) {
        let t = self.theme;
        let side = rect.width().min(rect.height()).min(120);
        let ox = rect.x0 + (rect.width() - side) / 2;
        let oy = rect.y0 + (rect.height() - side) / 2;
        let step = side / 5;
        let box_r = PixelRect::from_xywh(ox, oy, step * 5, step * 5);
        self.stroke_rect(box_r, 2, t.muted, clip);
        for i in 1..5 {
            self.draw_vline(ox + i * step, oy, oy + step * 5, 2, t.light_rule, clip);
            self.draw_hline(ox, ox + step * 5, oy + i * step, 2, t.light_rule, clip);
        }
    }

    /// Draws the E-Ink sleep state right before suspending the Kobo Libra Colour:
    /// - `PuzzlePoster`: per-puzzle clue-barcode & progress poster
    ///   (zero spoilers while unsolved; full framed pixel artwork + title when solved; shelf mosaic on library).
    /// - `CurrentPuzzle`: keeps the active puzzle sheet frozen right as you left it with a bottom SLEEPING pill.
    /// - `Cover`: minimalist 5×5 emblem cover sheet.
    pub fn render_sleep_overlay(
        &mut self,
        puzzles: &[Puzzle],
        docs: &[PuzzleDoc],
        active_idx: Option<usize>,
        prefs: &Preferences,
    ) {
        self.set_theme(prefs.color_theme);
        let t = self.theme;
        let full = self.full_rect();
        let sw = self.width as i32;
        let sh = self.height as i32;
        let cx = sw / 2;
        let landscape = self.is_landscape();
        let active_pair = active_idx.and_then(|i| Some((puzzles.get(i)?, docs.get(i)?)));

        match prefs.sleep_screen {
            SleepScreen::PuzzlePoster => {
                self.clear_paper();

                if let Some((puzzle, doc)) = active_pair {
                    if doc.solved {
                        if landscape {
                            // HORIZONTAL GALLERY SOLVED POSTER (`1680 × 1264`)
                            let art_box = PixelRect::from_xywh(136, (sh - 620) / 2, 620, 620);
                            self.stroke_rect(art_box, 4, t.ink, full);
                            self.render_mini_preview(puzzle, doc, art_box.expand(-24), full);

                            let rx = (art_box.x1 + 88) as f32;
                            let rcx = (art_box.x1 + 88 + (sw - 96 - (art_box.x1 + 88)) / 2) as f32;
                            let mut ry = (sh / 2 - 190) as f32;
                            let _ = rx;
                            self.draw_text_centered(
                                FontFace::Bold,
                                22.0,
                                &format!("PUZZLE #{:02}   ·   {} × {}   ·   SOLVED", puzzle.number, puzzle.width, puzzle.height),
                                rcx,
                                ry,
                                t.accent,
                                full,
                            );
                            ry += 68.0;
                            let right_w = (sw - 96 - (art_box.x1 + 88)).max(120) as f32;
                            let right_clip = PixelRect::new(art_box.x1 + 88, 0, sw - 96, sh);
                            let title_fit =
                                self.fit_text_width(FontFace::Bold, 48.0, &puzzle.title, right_w);
                            self.draw_text_centered(
                                FontFace::Bold,
                                48.0,
                                &title_fit,
                                rcx,
                                ry,
                                t.ink,
                                right_clip,
                            );
                            ry += 56.0;
                            if !puzzle.author.trim().is_empty() {
                                let author_raw = format!("by {}", puzzle.author);
                                let author_fit = self.fit_text_width(
                                    FontFace::Medium,
                                    25.0,
                                    &author_raw,
                                    right_w,
                                );
                                self.draw_text_centered(
                                    FontFace::Medium,
                                    25.0,
                                    &author_fit,
                                    rcx,
                                    ry,
                                    t.muted,
                                    right_clip,
                                );
                                ry += 42.0;
                            }
                            if doc.elapsed_secs > 0 {
                                self.draw_text_centered(
                                    FontFace::SemiBold,
                                    23.0,
                                    &format!("Solved in {}", format_duration_exact(doc.elapsed_secs)),
                                    rcx,
                                    ry,
                                    t.ink,
                                    full,
                                );
                                ry += 38.0;
                            }
                            self.draw_difficulty_bars(puzzle.difficulty, rcx as i32 - 34, ry as i32, full);
                            self.draw_sleep_pill(rcx as i32, (ry + 68.0) as i32, full);
                            return;
                        }

                        // PORTRAIT SOLVED POSTER
                        self.draw_text_centered(
                            FontFace::Bold,
                            22.0,
                            &format!("PUZZLE #{:02}   ·   {} × {}   ·   SOLVED", puzzle.number, puzzle.width, puzzle.height),
                            cx as f32,
                            230.0,
                            t.accent,
                            full,
                        );
                        let art_box = PixelRect::from_xywh(cx - 310, 290, 620, 620);
                        self.stroke_rect(art_box, 4, t.ink, full);
                        self.render_mini_preview(puzzle, doc, art_box.expand(-24), full);

                        let p_clip = PixelRect::new(48, 0, sw - 48, sh);
                        let p_max_w = (sw - 96).max(120) as f32;
                        let title_fit =
                            self.fit_text_width(FontFace::Bold, 46.0, &puzzle.title, p_max_w);
                        self.draw_text_centered(
                            FontFace::Bold,
                            46.0,
                            &title_fit,
                            cx as f32,
                            990.0,
                            t.ink,
                            p_clip,
                        );
                        if !puzzle.author.trim().is_empty() {
                            let author_raw = format!("by {}", puzzle.author);
                            let author_fit = self.fit_text_width(
                                FontFace::Medium,
                                25.0,
                                &author_raw,
                                p_max_w,
                            );
                            self.draw_text_centered(
                                FontFace::Medium,
                                25.0,
                                &author_fit,
                                cx as f32,
                                1044.0,
                                t.muted,
                                p_clip,
                            );
                        }
                        if doc.elapsed_secs > 0 {
                            self.draw_text_centered(
                                FontFace::SemiBold,
                                22.0,
                                &format!("Solved in {}", format_duration_exact(doc.elapsed_secs)),
                                cx as f32,
                                1094.0,
                                t.ink,
                                full,
                            );
                        }
                        self.draw_difficulty_bars(puzzle.difficulty, cx - 34, 1126, full);
                    } else {
                        // UNSOLVED UNIQUE POSTER (ZERO SPOILERS!)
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

                        let card_side = if landscape { 740 } else { 820 };
                        let bar_band = if landscape { 116 } else { 132 };
                        let inner_max = card_side - bar_band - 28;
                        let cell_px = (inner_max / puzzle.width.max(1) as i32)
                            .min(inner_max / puzzle.height.max(1) as i32)
                            .max(2);
                        let grid_w = cell_px * puzzle.width as i32;
                        let grid_h = cell_px * puzzle.height as i32;
                        let total_w = bar_band + grid_w;
                        let total_h = bar_band + grid_h;

                        let (fx0, fy0) = if landscape {
                            let left_area_cx = 490;
                            (left_area_cx - total_w / 2, (sh - total_h) / 2)
                        } else {
                            (cx - total_w / 2, 250 + (card_side - total_h) / 2)
                        };
                        let gx0 = fx0 + bar_band;
                        let gy0 = fy0 + bar_band;

                        let outer = PixelRect::from_xywh(fx0, fy0, total_w, total_h);
                        let grid_r = PixelRect::from_xywh(gx0, gy0, grid_w, grid_h);

                        let corner = PixelRect::new(fx0, fy0, gx0, gy0);
                        self.fill_rect(corner, t.seg_active, full);
                        if t.accent != t.seg_active {
                            self.fill_rect(
                                PixelRect::new(corner.x0, corner.y1 - 8, corner.x1, corner.y1),
                                t.accent,
                                full,
                            );
                        }
                        self.draw_text_centered(
                            FontFace::Bold,
                            if landscape { 42.0 } else { 46.0 },
                            &format!("{:02}", puzzle.number),
                            (corner.x0 + corner.x1) as f32 * 0.5,
                            (corner.y0 + corner.y1) as f32 * 0.5 - 6.0,
                            INK_WHITE,
                            full,
                        );

                        let col_sums: Vec<usize> = puzzle
                            .col_clues
                            .iter()
                            .map(|cl| cl.iter().map(|&v| v as usize).sum())
                            .collect();
                        let max_col = col_sums.iter().copied().max().unwrap_or(1).max(1);
                        let peak_col = col_sums
                            .iter()
                            .enumerate()
                            .max_by_key(|&(_, s)| s)
                            .map(|(i, _)| i)
                            .unwrap_or(0);
                        for (c, &sum) in col_sums.iter().enumerate() {
                            let cx0 = gx0 + c as i32 * cell_px;
                            if (c / 5) % 2 == 1 {
                                self.fill_rect(
                                    PixelRect::from_xywh(cx0, fy0, cell_px, bar_band),
                                    t.zebra,
                                    full,
                                );
                            }
                            let bh = ((sum as f32 / max_col as f32) * (bar_band - 28) as f32)
                                .round() as i32;
                            if bh > 2 {
                                let pad = if cell_px >= 6 {
                                    (cell_px / 5).clamp(1, 6)
                                } else {
                                    0
                                };
                                let bw = (cell_px - pad * 2).max(1);
                                let bar_r = PixelRect::from_xywh(cx0 + pad, gy0 - 8 - bh, bw, bh);
                                let col = if c == peak_col { t.accent } else { t.ink };
                                self.fill_rect(bar_r, col, full);
                            }
                        }

                        let row_sums: Vec<usize> = puzzle
                            .row_clues
                            .iter()
                            .map(|cl| cl.iter().map(|&v| v as usize).sum())
                            .collect();
                        let max_row = row_sums.iter().copied().max().unwrap_or(1).max(1);
                        let peak_row = row_sums
                            .iter()
                            .enumerate()
                            .max_by_key(|&(_, s)| s)
                            .map(|(i, _)| i)
                            .unwrap_or(0);
                        for (r, &sum) in row_sums.iter().enumerate() {
                            let ry0 = gy0 + r as i32 * cell_px;
                            if (r / 5) % 2 == 1 {
                                self.fill_rect(
                                    PixelRect::from_xywh(fx0, ry0, bar_band, cell_px),
                                    t.zebra,
                                    full,
                                );
                            }
                            let bw = ((sum as f32 / max_row as f32) * (bar_band - 28) as f32)
                                .round() as i32;
                            if bw > 2 {
                                let pad = if cell_px >= 6 {
                                    (cell_px / 5).clamp(1, 6)
                                } else {
                                    0
                                };
                                let bh = (cell_px - pad * 2).max(1);
                                let bar_r = PixelRect::from_xywh(gx0 - 8 - bw, ry0 + pad, bw, bh);
                                let col = if r == peak_row { t.accent } else { t.ink };
                                self.fill_rect(bar_r, col, full);
                            }
                        }

                        for r in 0..puzzle.height {
                            for c in 0..puzzle.width {
                                let st = doc.cell(r, c);
                                let cr = PixelRect::from_xywh(
                                    gx0 + c as i32 * cell_px,
                                    gy0 + r as i32 * cell_px,
                                    cell_px,
                                    cell_px,
                                );
                                match st {
                                    CellState::Filled => self.fill_rect(cr, t.ink, full),
                                    CellState::TrialFilled => self.fill_trial_hatch(cr, full),
                                    CellState::Crossed | CellState::TrialCrossed => {
                                        let dot = (cell_px / 5).clamp(1, 5).min(cell_px);
                                        let dx = cr.x0 + (cell_px - dot) / 2;
                                        let dy = cr.y0 + (cell_px - dot) / 2;
                                        let col = if st.is_trial() { t.trial } else { t.muted };
                                        self.fill_rect(PixelRect::from_xywh(dx, dy, dot, dot), col, full);
                                    }
                                    CellState::Empty => {}
                                }
                            }
                        }

                        for r in 0..=puzzle.height {
                            let y = gy0 + r as i32 * cell_px;
                            let major = r == 0 || r == puzzle.height || r % 5 == 0;
                            self.draw_hline(
                                gx0,
                                gx0 + grid_w,
                                y,
                                if major { 3 } else { 1 },
                                if major { t.ink } else { t.light_rule },
                                full,
                            );
                        }
                        for c in 0..=puzzle.width {
                            let x = gx0 + c as i32 * cell_px;
                            let major = c == 0 || c == puzzle.width || c % 5 == 0;
                            self.draw_vline(
                                x,
                                gy0,
                                gy0 + grid_h,
                                if major { 3 } else { 1 },
                                if major { t.ink } else { t.light_rule },
                                full,
                            );
                        }
                        self.stroke_rect(grid_r, 3, t.ink, full);
                        self.stroke_rect(outer, 4, t.ink, full);

                        let sub = if filled_now > 0 {
                            format!(
                                "{} × {}   ·   {}% FILLED   ({} / {})",
                                puzzle.width, puzzle.height, pct, filled_now, total_clue_ink
                            )
                        } else {
                            format!(
                                "{} × {}   ·   0% FILLED   ({} SQUARES)",
                                puzzle.width, puzzle.height, total_clue_ink
                            )
                        };

                        if landscape {
                            let rcx = outer.x1 + 60 + (sw - 80 - (outer.x1 + 60)) / 2;
                            let cap_y = sh / 2 - 130;
                            self.draw_text_centered(
                                FontFace::Bold,
                                42.0,
                                &format!("PUZZLE #{:02}", puzzle.number),
                                rcx as f32,
                                cap_y as f32,
                                t.ink,
                                full,
                            );
                            self.draw_text_centered(
                                FontFace::SemiBold,
                                22.0,
                                &sub,
                                rcx as f32,
                                (cap_y + 48) as f32,
                                t.muted,
                                full,
                            );
                            let bar_w = 460;
                            let bar_h = 18;
                            let bar_r = PixelRect::from_xywh(rcx - bar_w / 2, cap_y + 76, bar_w, bar_h);
                            self.stroke_rect(bar_r, 2, t.ink, full);
                            let fill_w = ((bar_w - 4) as f32 * (pct as f32 / 100.0)).round() as i32;
                            if fill_w > 0 {
                                self.fill_rect(
                                    PixelRect::from_xywh(bar_r.x0 + 2, bar_r.y0 + 2, fill_w, bar_h - 4),
                                    t.accent,
                                    full,
                                );
                            }
                            let mut next_y = cap_y + 116;
                            if doc.elapsed_secs >= 60 {
                                self.draw_text_centered(
                                    FontFace::Medium,
                                    21.0,
                                    &format!("{} elapsed", format_duration_quiet(doc.elapsed_secs)),
                                    rcx as f32,
                                    (next_y + 10) as f32,
                                    t.muted,
                                    full,
                                );
                                next_y += 38;
                            }
                            self.draw_difficulty_bars(puzzle.difficulty, rcx - 34, next_y, full);
                            self.draw_sleep_pill(rcx, next_y + 62, full);
                            return;
                        }

                        // PORTRAIT caption + progress bar below poster
                        let caption_y = outer.y1 + 66;
                        self.draw_text_centered(
                            FontFace::Bold,
                            38.0,
                            &format!("PUZZLE #{:02}", puzzle.number),
                            cx as f32,
                            caption_y as f32,
                            t.ink,
                            full,
                        );
                        self.draw_text_centered(
                            FontFace::SemiBold,
                            23.0,
                            &sub,
                            cx as f32,
                            (caption_y + 44) as f32,
                            t.muted,
                            full,
                        );

                        let bar_w = 480;
                        let bar_h = 18;
                        let bar_r = PixelRect::from_xywh(cx - bar_w / 2, caption_y + 68, bar_w, bar_h);
                        self.stroke_rect(bar_r, 2, t.ink, full);
                        let fill_w = ((bar_w - 4) as f32 * (pct as f32 / 100.0)).round() as i32;
                        if fill_w > 0 {
                            self.fill_rect(
                                PixelRect::from_xywh(bar_r.x0 + 2, bar_r.y0 + 2, fill_w, bar_h - 4),
                                t.accent,
                                full,
                            );
                        }
                        if doc.elapsed_secs >= 60 {
                            self.draw_text_centered(
                                FontFace::Medium,
                                20.0,
                                &format!("{} elapsed", format_duration_quiet(doc.elapsed_secs)),
                                cx as f32,
                                (caption_y + 114) as f32,
                                t.muted,
                                full,
                            );
                            self.draw_difficulty_bars(puzzle.difficulty, cx - 34, caption_y + 136, full);
                        } else {
                            self.draw_difficulty_bars(puzzle.difficulty, cx - 34, caption_y + 104, full);
                        }
                    }
                } else {
                    // LIBRARY SLEEP POSTER
                    let solved_n = docs.iter().filter(|d| d.solved).count();
                    if landscape {
                        // 4×2 Horizontal Shelf Mosaic on Left + Title & Sleeping Pill on Right
                        let tile = 200;
                        let gap = 20;
                        let mosaic_w = 4 * tile + 3 * gap;
                        let mosaic_h = 2 * tile + gap;
                        let gx0 = 120;
                        let gy0 = (sh - mosaic_h) / 2;
                        for slot in 0..8usize {
                            let col = (slot % 4) as i32;
                            let row = (slot / 4) as i32;
                            let tr = PixelRect::from_xywh(
                                gx0 + col * (tile + gap),
                                gy0 + row * (tile + gap),
                                tile,
                                tile,
                            );
                            self.stroke_rect(tr, 2, t.ink, full);
                            if let (Some(p), Some(d)) = (puzzles.get(slot), docs.get(slot)) {
                                if d.has_any_progress() {
                                    self.render_mini_preview(p, d, tr.expand(-10), full);
                                } else {
                                    self.draw_empty_grid_motif(tr.expand(-22), full);
                                }
                                if d.solved {
                                    self.fill_rect(
                                        PixelRect::new(tr.x0 + 2, tr.y1 - 8, tr.x1 - 2, tr.y1 - 2),
                                        t.accent,
                                        full,
                                    );
                                }
                            } else {
                                self.draw_empty_grid_motif(tr.expand(-28), full);
                            }
                        }
                        let rcx = gx0 + mosaic_w + (sw - 80 - (gx0 + mosaic_w)) / 2;
                        self.draw_text_centered(
                            FontFace::Bold,
                            44.0,
                            "NONOGRAMS",
                            rcx as f32,
                            (sh / 2 - 64) as f32,
                            t.ink,
                            full,
                        );
                        self.draw_text_centered(
                            FontFace::SemiBold,
                            24.0,
                            &format!("{} / {} SOLVED", solved_n, puzzles.len()),
                            rcx as f32,
                            (sh / 2 - 12) as f32,
                            t.muted,
                            full,
                        );
                        self.draw_sleep_pill(rcx, sh / 2 + 44, full);
                        return;
                    }

                    let grid_side = 660;
                    let cell_gap = 24;
                    let tile = (grid_side - cell_gap * 2) / 3;
                    let gx0 = cx - grid_side / 2;
                    let gy0 = 330;

                    for slot in 0..9usize {
                        let col = (slot % 3) as i32;
                        let row = (slot / 3) as i32;
                        let tr = PixelRect::from_xywh(
                            gx0 + col * (tile + cell_gap),
                            gy0 + row * (tile + cell_gap),
                            tile,
                            tile,
                        );
                        self.stroke_rect(tr, 2, t.ink, full);
                        if let (Some(p), Some(d)) = (puzzles.get(slot), docs.get(slot)) {
                            if d.has_any_progress() {
                                self.render_mini_preview(p, d, tr.expand(-10), full);
                            } else {
                                self.draw_empty_grid_motif(tr.expand(-22), full);
                            }
                            if d.solved {
                                self.fill_rect(
                                    PixelRect::new(tr.x0 + 2, tr.y1 - 8, tr.x1 - 2, tr.y1 - 2),
                                    t.accent,
                                    full,
                                );
                            }
                        } else {
                            self.draw_empty_grid_motif(tr.expand(-28), full);
                        }
                    }

                    self.draw_text_centered(
                        FontFace::Bold,
                        42.0,
                        "NONOGRAMS",
                        cx as f32,
                        (gy0 + grid_side + 82) as f32,
                        t.ink,
                        full,
                    );
                    self.draw_text_centered(
                        FontFace::SemiBold,
                        23.0,
                        &format!("{} / {} SOLVED", solved_n, puzzles.len()),
                        cx as f32,
                        (gy0 + grid_side + 130) as f32,
                        t.muted,
                        full,
                    );
                }

                self.draw_sleep_pill(cx, sh - 120, full);
            }
            SleepScreen::CurrentPuzzle => {
                let clear_halo = PixelRect::new(cx - 210, sh - 78, cx + 210, sh - 12);
                self.fill_rect(clear_halo, t.paper, full);
                self.draw_sleep_pill(cx, sh - 68, full);
            }
            SleepScreen::Cover => {
                self.clear_paper();
                let cy = sh / 2 - 40;
                let side = 220;
                let step = side / 5;
                let ox = cx - (step * 5) / 2;
                let oy = cy - (step * 5) / 2;
                let frame = PixelRect::from_xywh(ox, oy, step * 5, step * 5);
                self.stroke_rect(frame, 3, t.ink, full);
                for i in 1..5 {
                    self.draw_vline(ox + i * step, oy, oy + step * 5, 2, t.light_rule, full);
                    self.draw_hline(ox, ox + step * 5, oy + i * step, 2, t.light_rule, full);
                }
                let filled = [(0, 1), (0, 2), (1, 0), (1, 3), (2, 1), (2, 2), (3, 2), (4, 1)];
                for &(r, c) in &filled {
                    let cell = PixelRect::from_xywh(ox + c * step + 2, oy + r * step + 2, step - 3, step - 3);
                    self.fill_rect(cell, t.ink, full);
                }
                let accent_cell = PixelRect::from_xywh(ox + 3 * step + 2, oy + 3 * step + 2, step - 3, step - 3);
                self.fill_rect(accent_cell, t.accent, full);

                self.draw_text_centered(
                    FontFace::Bold,
                    38.0,
                    "NONOGRAMS",
                    cx as f32,
                    (oy + step * 5 + 66) as f32,
                    t.ink,
                    full,
                );
                let sub = match active_pair {
                    Some((p, d)) if d.solved => format!("#{:02}  {}  ({}×{})", p.number, p.title, p.width, p.height),
                    Some((p, _)) => format!("Puzzle #{:02}   ·   {}×{}", p.number, p.width, p.height),
                    None => "Paused".into(),
                };
                let sub_fit = self.fit_text_width(
                    FontFace::Medium,
                    22.0,
                    &sub,
                    (sw - 72).max(120) as f32,
                );
                let sub_clip = PixelRect::new(36, 0, sw - 36, sh);
                self.draw_text_centered(
                    FontFace::Medium,
                    22.0,
                    &sub_fit,
                    cx as f32,
                    (oy + step * 5 + 112) as f32,
                    t.muted,
                    sub_clip,
                );

                self.draw_sleep_pill(cx, sh - 120, full);
            }
        }
    }

    fn draw_sleep_pill(&mut self, cx: i32, y0: i32, clip: PixelRect) {
        let t = self.theme;
        let pill = PixelRect::from_xywh(cx - 94, y0, 188, 46);
        self.fill_rect(pill, t.seg_active, clip);
        if t.accent != t.seg_active {
            self.fill_rect(
                PixelRect::new(pill.x0, pill.y1 - 4, pill.x1, pill.y1),
                t.accent,
                clip,
            );
        }
        self.draw_text_centered(
            FontFace::Bold,
            20.0,
            "SLEEPING",
            cx as f32,
            (pill.y0 + pill.y1) as f32 * 0.5 - 1.0,
            INK_WHITE,
            clip,
        );
    }

    // =========================================================================
    // COMPACT 4-TAB HARDWARE SETTINGS (PEN | GRID | BUTTONS | STYLE)
    // Portrait (`1264 × 1680`): vertical column; Landscape (`1680 × 1264`): 2-column panel!
    // =========================================================================

    #[allow(clippy::too_many_arguments)]
    pub fn render_preferences_page(
        &mut self,
        prefs: &Preferences,
        meta: &LibraryMeta,
        stats_solved_count: usize,
        active_tab: PrefsTab,
        confirm_clear_history: bool,
        reset_modal: Option<SettingsResetModal>,
        keypad: Option<&PrefKeypad>,
        rotation_note: Option<&str>,
    ) -> Vec<HitRegion<PrefClick>> {
        self.clear_paper();
        let t = self.theme;
        let full = self.full_rect();
        let sw = self.width as i32;
        let landscape = self.is_landscape();
        let mut hits = Vec::new();

        // Unified finger-friendly hardware top bar
        let hdr_h = if landscape { 72 } else { 84 };
        let mid_y = hdr_h as f32 * 0.5;
        let back_rect = PixelRect::from_xywh(0, 0, 204, hdr_h);
        self.draw_back_chevron(28.0, mid_y, t.ink, full);
        self.draw_text(FontFace::SemiBold, 28.0, "Back", 50.0, mid_y + 10.0, t.ink, full);
        hits.push(HitRegion {
            rect: back_rect,
            id: PrefClick::Back,
        });

        self.draw_text_centered(
            FontFace::Bold,
            if landscape { 30.0 } else { 32.0 },
            "Settings",
            sw as f32 * 0.5,
            mid_y,
            t.ink,
            full,
        );

        let reset_h = if landscape { 48 } else { 56 };
        let reset_rect = PixelRect::from_xywh(sw - 196, (hdr_h - reset_h) / 2, 160, reset_h);
        if reset_modal.is_some() {
            self.fill_rect(reset_rect, t.seg_active, full);
        } else {
            self.stroke_rect(reset_rect, 2, t.ink, full);
        }
        self.draw_text_centered(
            FontFace::SemiBold,
            22.0,
            "Reset...",
            (reset_rect.x0 + reset_rect.x1) as f32 * 0.5,
            (reset_rect.y0 + reset_rect.y1) as f32 * 0.5,
            if reset_modal.is_some() { INK_WHITE } else { t.ink },
            full,
        );
        hits.push(HitRegion {
            rect: reset_rect,
            id: PrefClick::ResetDefaults,
        });

        self.draw_hline(0, sw, hdr_h - 2, 2, t.ink, full);

        // 4 solid finger-sized hardware tabs aligned to the unified 36 px page rail
        let tab_y = hdr_h + if landscape { 10 } else { 14 };
        let tab_h = if landscape { 54 } else { 62 };
        let margin = 36;
        let total_tab_w = sw - margin * 2;
        let tab_w = total_tab_w / 4;
        for (i, tab) in PrefsTab::ALL.iter().enumerate() {
            let x0 = margin + i as i32 * tab_w;
            let w = if i == 3 {
                (margin + total_tab_w) - x0
            } else {
                tab_w + 1
            };
            let r = PixelRect::from_xywh(x0, tab_y, w, tab_h);
            let selected = *tab == active_tab;
            if selected {
                self.fill_rect(r, t.seg_active, full);
                if t.accent != t.seg_active {
                    self.fill_rect(PixelRect::new(r.x0, r.y1 - 5, r.x1, r.y1), t.accent, full);
                }
            } else {
                self.stroke_rect(r, 2, t.ink, full);
            }
            self.draw_text_centered(
                FontFace::Bold,
                24.0,
                tab.label(),
                (r.x0 + r.x1) as f32 * 0.5,
                (r.y0 + r.y1) as f32 * 0.5 - if selected && t.accent != t.seg_active { 1.5 } else { 0.0 },
                if selected { INK_WHITE } else { t.ink },
                full,
            );
            hits.push(HitRegion {
                rect: r,
                id: PrefClick::SwitchTab(*tab),
            });
        }

        let content_y = tab_y + tab_h + if landscape { 16 } else { 20 };
        match active_tab {
            PrefsTab::Pen => self.render_prefs_pen(prefs, content_y, &mut hits, full),
            PrefsTab::Grid => self.render_prefs_grid(
                prefs,
                meta,
                stats_solved_count,
                confirm_clear_history,
                content_y,
                &mut hits,
                full,
            ),
            PrefsTab::Buttons => {
                self.render_prefs_buttons(prefs, content_y, rotation_note, &mut hits, full)
            }
            PrefsTab::Style => self.render_prefs_style(prefs, content_y, &mut hits, full),
        }

        if let Some(kp) = keypad {
            hits.clear();
            self.render_pref_keypad_modal(kp, &mut hits, full);
        } else if let Some(modal) = reset_modal {
            hits.clear();
            self.render_settings_reset_modal(active_tab, modal, &mut hits, full);
        }

        hits
    }

    fn render_prefs_pen(
        &mut self,
        prefs: &Preferences,
        start_y: i32,
        hits: &mut Vec<HitRegion<PrefClick>>,
        clip: PixelRect,
    ) {
        let landscape = self.is_landscape();
        let sw = self.width as i32;
        let (lx, lw, rx, rw) = if landscape {
            let cw = (sw - 72 - 48) / 2;
            (36, cw, 36 + cw + 48, cw)
        } else {
            (36, sw - 72, 36, sw - 72)
        };
        if landscape {
            self.draw_vline(lx + lw + 24, start_y + 8, self.height as i32 - 36, 2, self.theme.light_rule, clip);
        }

        let mut ly = start_y;
        ly = self.draw_segmented_row_in(
            lx,
            lw,
            ly,
            landscape,
            "Pen Hardware",
            "Swaps reversed side button and tail inputs (Metapen M2 / MPP)",
            &PenHardware::ALL
                .iter()
                .map(|&hw| (hw.label(), hw == prefs.pen_hardware, PrefClick::SetPenHardware(hw)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );

        ly = self.draw_segmented_row_in(
            lx,
            lw,
            ly,
            landscape,
            "Thumb / Side Button",
            "Action while holding the button under your thumb",
            &StylusAction::ALL
                .iter()
                .map(|&a| (a.label(), a == prefs.thumb_action, PrefClick::SetThumbAction(a)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );

        ly = self.draw_segmented_row_in(
            lx,
            lw,
            ly,
            landscape,
            "Back / Tail End",
            "Action for the tail end of the stylus",
            &StylusAction::ALL
                .iter()
                .map(|&a| (a.label(), a == prefs.tail_action, PrefClick::SetTailAction(a)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );

        let nib_t = ((prefs.nib_boldness_mm - MIN_NIB_MM) / (MAX_NIB_MM - MIN_NIB_MM)).clamp(0.0, 1.0);
        let nib_lbl = format!("{:.2} mm", prefs.nib_boldness_mm);
        ly = self.draw_eink_slider_row_in(
            lx,
            lw,
            ly,
            landscape,
            SliderTarget::PencilBoldness,
            "Pencil Boldness",
            "Freehand stroke thickness in mm (tap value to type)",
            &nib_lbl,
            "0.10",
            "1.00",
            nib_t,
            prefs.nib_base_px(),
            hits,
            clip,
        );

        ly = self.draw_toggle_row_in(
            lx,
            lw,
            ly,
            landscape,
            "Pressure Sensitivity",
            "Vary stroke width with stylus pressure",
            prefs.pressure_sensitivity,
            PrefClick::TogglePressure,
            hits,
            clip,
        );

        let mut ry = if landscape { start_y } else { ly };

        ry = self.draw_toggle_row_in(
            rx,
            rw,
            ry,
            landscape,
            "Line Out-and-Back Fill",
            "Draw a line through square(s) and back to fill black",
            prefs.auto_fill_line_back,
            PrefClick::ToggleAutoFillLineBack,
            hits,
            clip,
        );

        ry = self.draw_toggle_row_in(
            rx,
            rw,
            ry,
            landscape,
            "Color-In Fill (% Shaded)",
            "Manually color a square past % to snap solid black",
            prefs.auto_fill_shaded,
            PrefClick::ToggleAutoFillShaded,
            hits,
            clip,
        );

        if prefs.auto_fill_shaded {
            let pct = prefs.fill_percent.clamp(MIN_FILL_PERCENT, MAX_FILL_PERCENT);
            let pct_t = (pct - MIN_FILL_PERCENT) as f32
                / (MAX_FILL_PERCENT - MIN_FILL_PERCENT) as f32;
            let pct_lbl = format!("{}%", pct);
            ry = self.draw_eink_slider_row_in(
                rx,
                rw,
                ry,
                landscape,
                SliderTarget::FillPercent,
                "Fill Area (% Shaded)",
                "Percent of a square to shade before snapping black (tap value)",
                &pct_lbl,
                "5%",
                "100%",
                pct_t,
                pct as f32 / 100.0,
                hits,
                clip,
            );
        }

        if prefs.any_auto_fill_enabled() {
            ry = self.draw_toggle_row_in(
                rx,
                rw,
                ry,
                landscape,
                "Live Trailing Fill",
                "Snap squares black immediately behind your nib",
                prefs.live_trailing_fill,
                PrefClick::ToggleLiveTrailing,
                hits,
                clip,
            );
        }

        ry = self.draw_toggle_row_in(
            rx,
            rw,
            ry,
            landscape,
            "Straight Line to Row/Column of ×",
            "Drag a straight line through empty cells to fill them with ×",
            prefs.auto_x_line_enabled,
            PrefClick::ToggleAutoXLine,
            hits,
            clip,
        );

        let _ = self.draw_toggle_row_in(
            rx,
            rw,
            ry,
            landscape,
            "Single-Cell × Auto-Snap",
            "Two crossing diagonals inside one square snap to uniform ×",
            prefs.auto_x_single_enabled,
            PrefClick::ToggleAutoXSingle,
            hits,
            clip,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn render_prefs_grid(
        &mut self,
        prefs: &Preferences,
        meta: &LibraryMeta,
        stats_solved_count: usize,
        confirm_clear_history: bool,
        start_y: i32,
        hits: &mut Vec<HitRegion<PrefClick>>,
        clip: PixelRect,
    ) {
        let landscape = self.is_landscape();
        let sw = self.width as i32;
        let (lx, lw, rx, rw) = if landscape {
            let cw = (sw - 72 - 48) / 2;
            (36, cw, 36 + cw + 48, cw)
        } else {
            (36, sw - 72, 36, sw - 72)
        };
        if landscape {
            self.draw_vline(lx + lw + 24, start_y + 8, self.height as i32 - 36, 2, self.theme.light_rule, clip);
        }
        // Compact vertical spacing on Grid tab so all 10 settings + Data & Stats fit comfortably in BOTH orientations!
        let compact = true;

        let mut ly = start_y;
        ly = self.draw_toggle_row_in(
            lx,
            lw,
            ly,
            compact,
            "5-Block Clue Shading",
            "Shade alternating 5-row and 5-column clue bands",
            prefs.clue_zebra_bands,
            PrefClick::ToggleZebraBands,
            hits,
            clip,
        );
        ly = self.draw_toggle_row_in(
            lx,
            lw,
            ly,
            compact,
            "Outer Index Ticks (5 / 10 / 15)",
            "Small reference numbers along the right and bottom grid edges",
            prefs.border_index_ticks,
            PrefClick::ToggleBorderTicks,
            hits,
            clip,
        );
        ly = self.draw_toggle_row_in(
            lx,
            lw,
            ly,
            compact,
            "Hover Alignment Ticks",
            "Show 4 px alignment ticks on the clue border while hovering",
            prefs.hover_margin_ticks,
            PrefClick::ToggleHoverTicks,
            hits,
            clip,
        );
        ly = self.draw_toggle_row_in(
            lx,
            lw,
            ly,
            compact,
            "Top-Left 1:1 Miniature Preview",
            "Live small pixel preview of your artwork in the grid corner",
            prefs.mini_preview_corner,
            PrefClick::ToggleMiniPreview,
            hits,
            clip,
        );
        ly = self.draw_toggle_row_in(
            lx,
            lw,
            ly,
            compact,
            "Show Drag Span Counter",
            "Display live cell count while shading or crossing a strip",
            prefs.drag_length_counter,
            PrefClick::ToggleDragCounter,
            hits,
            clip,
        );
        ly = self.draw_toggle_row_in(
            lx,
            lw,
            ly,
            compact,
            "Resume Last Puzzle on Startup",
            "Open directly onto the last puzzle sheet instead of the library",
            prefs.resume_last_puzzle,
            PrefClick::ToggleResumeLast,
            hits,
            clip,
        );
        ly = self.draw_toggle_row_in(
            lx,
            lw,
            ly,
            compact,
            "Show Battery Indicator",
            "Show battery icon and percentage in library & puzzle bars",
            prefs.show_battery,
            PrefClick::ToggleShowBattery,
            hits,
            clip,
        );
        ly = self.draw_segmented_row_in(
            lx,
            lw,
            ly,
            compact,
            "Auto-Sleep",
            "Put the device to sleep automatically when idle",
            &AutoSleep::ALL
                .iter()
                .map(|&a| (a.label(), a == prefs.auto_sleep, PrefClick::SetAutoSleep(a)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );

        let mut ry = if landscape { start_y } else { ly };
        ry = self.draw_segmented_row_in(
            rx,
            rw,
            ry,
            compact,
            "Solve Timer Display",
            "Live counts every second (pauses at 90s idle); Minutes saves more battery",
            &TimerMode::ALL
                .iter()
                .map(|&m| (m.label(), m == prefs.timer_mode, PrefClick::SetTimerMode(m)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );
        ry = self.draw_segmented_row_in(
            rx,
            rw,
            ry,
            compact,
            "Show Clock",
            "Show current time on the puzzle screen (updates once per minute)",
            &ClockMode::ALL
                .iter()
                .map(|&m| (m.label(), m == prefs.clock_mode, PrefClick::SetClockMode(m)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );
        ry = self.draw_segmented_row_in(
            rx,
            rw,
            ry,
            compact,
            "E-Ink Clean Refresh",
            "Scene Changes flashes on menus/zoom; other options also flash mid-solve",
            &RefreshCadence::ALL
                .iter()
                .map(|&r| (r.label(), r == prefs.refresh_cadence, PrefClick::SetRefreshCadence(r)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );
        ry = self.draw_segmented_row_in(
            rx,
            rw,
            ry,
            compact,
            "Sleep Screen",
            "Image shown while the device is asleep",
            &SleepScreen::ALL
                .iter()
                .map(|&s| (s.label(), s == prefs.sleep_screen, PrefClick::SetSleepScreen(s)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );

        let t = self.theme;
        // Quiet Data, Statistics & Solved History section
        ry += 22;
        self.draw_text(
            FontFace::Bold,
            20.0,
            "STATISTICS & SOLVED HISTORY",
            rx as f32,
            (ry + 20) as f32,
            t.muted,
            clip,
        );
        self.draw_hline(rx, rx + rw, ry + 32, 2, t.ink, clip);
        ry += 48;

        let hist_desc = format!(
            "{} in stats  ·  {} solved remembered (wipe clears stats & removed archive; shelf stays).",
            stats_solved_count,
            meta.solved_ids.len(),
        );
        let hist_fit = self.fit_text_width(FontFace::Regular, 18.0, &hist_desc, rw as f32);
        let hist_clip = PixelRect::new(rx, ry, rx + rw, ry + 34).intersect(clip);
        self.draw_text(
            FontFace::Regular,
            18.0,
            &hist_fit,
            rx as f32,
            (ry + 20) as f32,
            t.muted,
            hist_clip,
        );

        let btn_y = ry + 38;
        let stats_btn = PixelRect::from_xywh(rx, btn_y, 210, 50);
        self.fill_rect(stats_btn, t.seg_active, clip);
        self.draw_text_centered(
            FontFace::Bold,
            20.0,
            "View Statistics",
            (stats_btn.x0 + stats_btn.x1) as f32 * 0.5,
            (stats_btn.y0 + stats_btn.y1) as f32 * 0.5,
            INK_WHITE,
            clip,
        );
        hits.push(HitRegion {
            rect: stats_btn,
            id: PrefClick::OpenStats,
        });

        let wipe_btn = PixelRect::from_xywh(stats_btn.x1 + 14, btn_y, 316, 50);
        if confirm_clear_history {
            self.fill_rect(wipe_btn, t.alert, clip);
        } else {
            self.stroke_rect(wipe_btn, 2, t.ink, clip);
        }
        self.draw_text_centered(
            FontFace::Bold,
            19.0,
            if confirm_clear_history {
                "Tap Again to Confirm Wipe"
            } else {
                "Wipe History & Stats"
            },
            (wipe_btn.x0 + wipe_btn.x1) as f32 * 0.5,
            (wipe_btn.y0 + wipe_btn.y1) as f32 * 0.5,
            if confirm_clear_history { INK_WHITE } else { t.ink },
            clip,
        );
        hits.push(HitRegion {
            rect: wipe_btn,
            id: PrefClick::ClearSolvedHistory,
        });

        if !meta.removed_builtin_ids.is_empty() {
            let restore_btn = if landscape {
                PixelRect::from_xywh(rx, btn_y + 62, 280, 48)
            } else {
                PixelRect::from_xywh(wipe_btn.x1 + 14, btn_y, 280, 50)
            };
            self.stroke_rect(restore_btn, 2, t.ink, clip);
            self.draw_text_centered(
                FontFace::SemiBold,
                19.0,
                &format!("Restore {} Starter(s)", meta.removed_builtin_ids.len()),
                (restore_btn.x0 + restore_btn.x1) as f32 * 0.5,
                (restore_btn.y0 + restore_btn.y1) as f32 * 0.5,
                t.ink,
                clip,
            );
            hits.push(HitRegion {
                rect: restore_btn,
                id: PrefClick::RestoreBuiltins,
            });
        }
    }

    fn render_prefs_buttons(
        &mut self,
        prefs: &Preferences,
        start_y: i32,
        rotation_note: Option<&str>,
        hits: &mut Vec<HitRegion<PrefClick>>,
        clip: PixelRect,
    ) {
        let landscape = self.is_landscape();
        let sw = self.width as i32;
        let (lx, lw, rx, rw) = if landscape {
            let cw = (sw - 72 - 48) / 2;
            (36, cw, 36 + cw + 48, cw)
        } else {
            (36, sw - 72, 36, sw - 72)
        };

        let compact = true;
        let (primary_btn, secondary_btn) = if landscape {
            ("Left Button", "Right Button")
        } else {
            ("Top Button", "Bottom Button")
        };

        let mut ly = start_y;
        ly = self.draw_segmented_row_in(
            lx,
            lw,
            ly,
            compact,
            &format!("{} — Short Tap", primary_btn),
            "Quick press action while solving",
            &ButtonTapAction::ALL
                .iter()
                .map(|&a| (a.label(), a == prefs.top_button_tap, PrefClick::SetTopTap(a)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );
        ly = self.draw_segmented_row_in(
            lx,
            lw,
            ly,
            compact,
            &format!("{} — Double-Tap", primary_btn),
            "Two quick presses (default: Refresh)",
            &ButtonDoubleTapAction::ALL
                .iter()
                .map(|&a| (a.label(), a == prefs.top_button_double_tap, PrefClick::SetTopDoubleTap(a)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );
        ly = self.draw_segmented_row_in(
            lx,
            lw,
            ly,
            compact,
            &format!("{} — Hold", primary_btn),
            "Active while the button is held down",
            &ButtonHoldAction::ALL
                .iter()
                .map(|&a| (a.label(), a == prefs.top_button_hold, PrefClick::SetTopHold(a)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );

        let mut ry = if landscape { start_y } else { ly };
        ry = self.draw_segmented_row_in(
            rx,
            rw,
            ry,
            compact,
            &format!("{} — Short Tap", secondary_btn),
            "Quick press action while solving",
            &ButtonTapAction::ALL
                .iter()
                .map(|&a| (a.label(), a == prefs.bottom_button_tap, PrefClick::SetBottomTap(a)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );
        ry = self.draw_segmented_row_in(
            rx,
            rw,
            ry,
            compact,
            &format!("{} — Double-Tap", secondary_btn),
            "Two quick presses (default: Reset Zoom)",
            &ButtonDoubleTapAction::ALL
                .iter()
                .map(|&a| (a.label(), a == prefs.bottom_button_double_tap, PrefClick::SetBottomDoubleTap(a)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );
        ry = self.draw_segmented_row_in(
            rx,
            rw,
            ry,
            compact,
            &format!("{} — Hold", secondary_btn),
            "Active while the button is held down",
            &ButtonHoldAction::ALL
                .iter()
                .map(|&a| (a.label(), a == prefs.bottom_button_hold, PrefClick::SetBottomHold(a)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );

        if landscape {
            self.draw_vline(lx + lw + 24, start_y + 8, ly.max(ry) - 8, 2, self.theme.light_rule, clip);
        }

        let rot_y = ly.max(ry) + if landscape { 10 } else { 0 };
        let mut next_y = self.draw_segmented_row_in(
            36,
            sw - 72,
            rot_y,
            compact,
            "Screen Rotation (4-Way)",
            "Auto-rotates screen, touch & buttons (Top = Left, Bottom = Right in Landscape)",
            &RotationMode::ALL
                .iter()
                .map(|&m| (m.label(), m == prefs.rotation_mode, PrefClick::SetRotationMode(m)))
                .collect::<Vec<_>>(),
            hits,
            clip,
        );
        if let Some(note) = rotation_note {
            self.draw_text(
                FontFace::Regular,
                18.0,
                &truncate_label(note, if landscape { 120 } else { 88 }),
                36.0,
                (next_y + 24) as f32,
                self.theme.muted,
                clip,
            );
            next_y += 38;
        }

        let toggle_y = next_y + 4;
        if landscape {
            let _ = self.draw_toggle_row_in(
                lx,
                lw,
                toggle_y,
                compact,
                "SleepCover Auto-Sleep",
                "Sleep and wake when closing or opening a magnetic cover",
                prefs.sleep_cover_enabled,
                PrefClick::ToggleSleepCover,
                hits,
                clip,
            );
            let _ = self.draw_toggle_row_in(
                rx,
                rw,
                toggle_y,
                compact,
                "Left-Edge Light Swipe",
                "Slide a finger along the left edge to adjust brightness",
                prefs.edge_frontlight_swipe,
                PrefClick::ToggleEdgeFrontlight,
                hits,
                clip,
            );
        } else {
            let y2 = self.draw_toggle_row_in(
                36,
                sw - 72,
                toggle_y,
                compact,
                "SleepCover Auto-Sleep",
                "Sleep and wake when closing or opening a magnetic cover",
                prefs.sleep_cover_enabled,
                PrefClick::ToggleSleepCover,
                hits,
                clip,
            );
            let _ = self.draw_toggle_row_in(
                36,
                sw - 72,
                y2,
                compact,
                "Left-Edge Light Swipe",
                "Slide a finger along the left edge to adjust frontlight brightness",
                prefs.edge_frontlight_swipe,
                PrefClick::ToggleEdgeFrontlight,
                hits,
                clip,
            );
        }
    }

    fn render_prefs_style(
        &mut self,
        prefs: &Preferences,
        mut y: i32,
        hits: &mut Vec<HitRegion<PrefClick>>,
        clip: PixelRect,
    ) {
        let t = self.theme;
        let sw = self.width as i32;
        let landscape = self.is_landscape();

        // Section 1: Color palette selector with live ink swatch bars
        self.draw_text(
            FontFace::Bold,
            22.0,
            "COLOR PALETTE",
            36.0,
            (y + 24) as f32,
            t.muted,
            clip,
        );
        self.draw_hline(36, sw - 36, y + 36, 2, t.ink, clip);
        y += 52;

        let total_w = sw - 72;
        let gap = 14;
        let btn_w = (total_w - gap * 4) / 5;
        let btn_h = if landscape { 78 } else { 84 };
        for (i, &ct) in ColorTheme::ALL.iter().enumerate() {
            let bx = 36 + i as i32 * (btn_w + gap);
            let bw = if i == 4 { (36 + total_w) - bx } else { btn_w };
            let r = PixelRect::from_xywh(bx, y, bw, btn_h);
            let sel = ct == prefs.color_theme;
            let p = ct.palette();

            if sel {
                self.fill_rect(r, p.seg_active, clip);
            } else {
                self.stroke_rect(r, 2, t.ink, clip);
            }

            let sw_y = r.y1 - 14;
            let half = (r.width() - 4) / 2;
            self.fill_rect(PixelRect::new(r.x0 + 2, sw_y, r.x0 + 2 + half, r.y1 - 2), p.accent, clip);
            self.fill_rect(PixelRect::new(r.x0 + 2 + half, sw_y, r.x1 - 2, r.y1 - 2), p.trial, clip);
            if sel {
                self.draw_hline(r.x0 + 2, r.x1 - 2, sw_y - 2, 2, INK_WHITE, clip);
            }

            self.draw_text_centered(
                FontFace::Bold,
                22.0,
                ct.label(),
                (r.x0 + r.x1) as f32 * 0.5,
                (r.y0 + sw_y) as f32 * 0.5,
                if sel { INK_WHITE } else { t.ink },
                clip,
            );
            hits.push(HitRegion {
                rect: r,
                id: PrefClick::SetColorTheme(ct),
            });
        }
        y += btn_h + 18;

        self.draw_text(
            FontFace::Regular,
            21.0,
            prefs.color_theme.description(),
            36.0,
            (y + 18) as f32,
            t.ink,
            clip,
        );
        y += 38;

        let chips: [(&str, Rgb); 4] = [
            ("Grid Ink", t.ink),
            ("UI Accent", t.accent),
            ("Trial Pencil", t.trial),
            ("Clue Shading", t.zebra),
        ];
        let chip_w = total_w / 4;
        for (i, &(lbl, col)) in chips.iter().enumerate() {
            let cx = 36 + i as i32 * chip_w;
            let sq = PixelRect::from_xywh(cx, y + 6, 26, 26);
            self.fill_rect(sq, col, clip);
            self.stroke_rect(sq, 1, t.ink, clip);
            self.draw_text(
                FontFace::Medium,
                19.0,
                lbl,
                (cx + 38) as f32,
                (y + 26) as f32,
                t.muted,
                clip,
            );
        }
        y += 62;

        // Section 2: Layout (3 side-by-side cards in Landscape, stacked in Portrait)
        self.draw_text(
            FontFace::Bold,
            22.0,
            "LAYOUT",
            36.0,
            (y + 24) as f32,
            t.muted,
            clip,
        );
        self.draw_hline(36, sw - 36, y + 36, 2, t.ink, clip);
        y += 54;

        if landscape {
            let card_gap = 20;
            let card_w = (total_w - card_gap * 2) / 3;
            let card_h = 260;
            for (i, style) in DesignStyle::ALL.iter().copied().enumerate() {
                let cx = 36 + i as i32 * (card_w + card_gap);
                let w = if i == 2 { (36 + total_w) - cx } else { card_w };
                let selected = prefs.design_style == style;
                let card = PixelRect::from_xywh(cx, y, w, card_h);
                if selected {
                    self.fill_rect(card, t.seg_active, clip);
                    if t.accent != t.seg_active {
                        self.fill_rect(PixelRect::new(card.x0, card.y0, card.x1, card.y0 + 8), t.accent, clip);
                    }
                } else {
                    self.stroke_rect(card, 2, t.ink, clip);
                }
                let fg = if selected { INK_WHITE } else { t.ink };
                let sub_fg = if selected { t.on_dark_muted } else { t.muted };
                self.draw_text(FontFace::Bold, 32.0, style.label(), (cx + 28) as f32, (y + 64) as f32, fg, card);
                if selected {
                    let badge = PixelRect::from_xywh(card.x1 - 122, y + 34, 96, 34);
                    self.fill_rect(badge, t.accent, card);
                    self.draw_text_centered(
                        FontFace::Bold,
                        17.0,
                        "ACTIVE",
                        (badge.x0 + badge.x1) as f32 * 0.5,
                        (badge.y0 + badge.y1) as f32 * 0.5,
                        INK_WHITE,
                        card,
                    );
                }
                // Split description cleanly across 2 readable lines inside the horizontal card
                let (l1, l2) = match style {
                    DesignStyle::Instrument => (
                        "Compact top bar,",
                        "4-col landscape / 2-col portrait",
                    ),
                    DesignStyle::Paperback => (
                        "No top bar, puzzle # in corner,",
                        "quiet bottom footer",
                    ),
                    DesignStyle::Pocket => (
                        "Bold inverted badges,",
                        "double outer frame",
                    ),
                };
                self.draw_text(FontFace::Regular, 21.0, l1, (cx + 28) as f32, (y + 124) as f32, sub_fg, card);
                self.draw_text(FontFace::Regular, 21.0, l2, (cx + 28) as f32, (y + 158) as f32, sub_fg, card);
                hits.push(HitRegion {
                    rect: card,
                    id: PrefClick::SetStyle(style),
                });
            }
        } else {
            for style in DesignStyle::ALL {
                let selected = prefs.design_style == style;
                let card = PixelRect::from_xywh(36, y, total_w, 168);
                if selected {
                    self.fill_rect(card, t.seg_active, clip);
                    if t.accent != t.seg_active {
                        self.fill_rect(PixelRect::new(card.x0, card.y0, card.x0 + 8, card.y1), t.accent, clip);
                    }
                } else {
                    self.stroke_rect(card, 2, t.ink, clip);
                }
                let fg = if selected { INK_WHITE } else { t.ink };
                let sub_fg = if selected { t.on_dark_muted } else { t.muted };

                self.draw_text(
                    FontFace::Bold,
                    32.0,
                    style.label(),
                    68.0,
                    (y + 62) as f32,
                    fg,
                    clip,
                );
                self.draw_text(
                    FontFace::Regular,
                    22.0,
                    style.description(),
                    68.0,
                    (y + 108) as f32,
                    sub_fg,
                    clip,
                );
                if selected {
                    let badge = PixelRect::from_xywh(card.x1 - 132, y + 30, 102, 36);
                    self.fill_rect(badge, t.accent, clip);
                    self.draw_text_centered(
                        FontFace::Bold,
                        18.0,
                        "ACTIVE",
                        (badge.x0 + badge.x1) as f32 * 0.5,
                        (badge.y0 + badge.y1) as f32 * 0.5,
                        INK_WHITE,
                        clip,
                    );
                }
                hits.push(HitRegion {
                    rect: card,
                    id: PrefClick::SetStyle(style),
                });
                y += 190;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_toggle_row_in(
        &mut self,
        x0: i32,
        w: i32,
        y: i32,
        compact: bool,
        title: &str,
        desc: &str,
        value: bool,
        click: PrefClick,
        hits: &mut Vec<HitRegion<PrefClick>>,
        clip: PixelRect,
    ) -> i32 {
        let t = self.theme;
        let row_h = if compact { 86 } else { 100 };
        let sw_w = if compact { 126 } else { 148 };
        let sw_h = if compact { 46 } else { 54 };
        let row = PixelRect::from_xywh(x0, y, w, row_h);
        let txt_clip = PixelRect::new(x0, y, x0 + w - sw_w - 14, y + row_h).intersect(clip);
        self.draw_text(
            FontFace::SemiBold,
            if compact { 23.0 } else { 25.0 },
            title,
            x0 as f32,
            (y + if compact { 33 } else { 38 }) as f32,
            t.ink,
            txt_clip,
        );
        self.draw_text(
            FontFace::Regular,
            if compact { 18.0 } else { 20.0 },
            desc,
            x0 as f32,
            (y + if compact { 61 } else { 69 }) as f32,
            t.muted,
            txt_clip,
        );

        let sw = PixelRect::from_xywh(x0 + w - sw_w, y + (row_h - sw_h) / 2, sw_w, sw_h);
        if value {
            self.fill_rect(sw, t.accent, clip);
            self.draw_text_centered(
                FontFace::Bold,
                21.0,
                "ON",
                (sw.x0 + sw.x1) as f32 * 0.5,
                (sw.y0 + sw.y1) as f32 * 0.5,
                INK_WHITE,
                clip,
            );
        } else {
            self.stroke_rect(sw, 2, t.ink, clip);
            self.draw_text_centered(
                FontFace::SemiBold,
                21.0,
                "OFF",
                (sw.x0 + sw.x1) as f32 * 0.5,
                (sw.y0 + sw.y1) as f32 * 0.5,
                t.ink,
                clip,
            );
        }

        self.draw_hline(x0, x0 + w, y + row_h - 1, 2, t.light_rule, clip);
        hits.push(HitRegion {
            rect: row,
            id: click,
        });
        y + row_h
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_segmented_row_in(
        &mut self,
        x0: i32,
        w: i32,
        y: i32,
        compact: bool,
        title: &str,
        desc: &str,
        options: &[(&str, bool, PrefClick)],
        hits: &mut Vec<HitRegion<PrefClick>>,
        clip: PixelRect,
    ) -> i32 {
        let t = self.theme;
        let row_h = if compact { 136 } else { 154 };
        let txt_clip = PixelRect::new(x0, y, x0 + w, y + row_h).intersect(clip);
        self.draw_text(
            FontFace::SemiBold,
            if compact { 23.0 } else { 25.0 },
            title,
            x0 as f32,
            (y + if compact { 32 } else { 36 }) as f32,
            t.ink,
            txt_clip,
        );
        self.draw_text(
            FontFace::Regular,
            if compact { 18.0 } else { 20.0 },
            desc,
            x0 as f32,
            (y + if compact { 58 } else { 66 }) as f32,
            t.muted,
            txt_clip,
        );

        let seg_y0 = y + if compact { 70 } else { 82 };
        let seg_h = if compact { 48 } else { 54 };
        let n = options.len().max(1) as i32;
        let seg_w = w / n;
        let font_sz = if compact && options.len() >= 5 {
            17.5
        } else if options.len() >= 6 {
            18.5
        } else {
            20.5
        };

        for (i, &(label, selected, click)) in options.iter().enumerate() {
            let sx = x0 + i as i32 * seg_w;
            let sw = if i + 1 == options.len() {
                (x0 + w) - sx
            } else {
                seg_w + 1
            };
            let r = PixelRect::from_xywh(sx, seg_y0, sw, seg_h);
            if selected {
                self.fill_rect(r, t.seg_active, clip);
            } else {
                self.stroke_rect(r, 2, t.ink, clip);
            }
            self.draw_text_centered(
                FontFace::SemiBold,
                font_sz,
                label,
                (r.x0 + r.x1) as f32 * 0.5,
                (r.y0 + r.y1) as f32 * 0.5,
                if selected { INK_WHITE } else { t.ink },
                clip,
            );
            hits.push(HitRegion { rect: r, id: click });
        }

        self.draw_hline(x0, x0 + w, y + row_h - 1, 2, t.light_rule, clip);
        y + row_h
    }

    /// High-contrast E-Ink slider with `-`/`+` steppers, live preview swatch,
    /// and a large tappable numeric readout box that opens the manual entry keypad.
    #[allow(clippy::too_many_arguments)]
    fn draw_eink_slider_row_in(
        &mut self,
        x0: i32,
        w: i32,
        y: i32,
        compact: bool,
        target: SliderTarget,
        title: &str,
        desc: &str,
        value_label: &str,
        min_label: &str,
        max_label: &str,
        norm: f32,
        preview_metric: f32,
        hits: &mut Vec<HitRegion<PrefClick>>,
        clip: PixelRect,
    ) -> i32 {
        let t = self.theme;
        let row_h = if compact { 148 } else { 164 };

        let val_w = if compact { 156 } else { 180 };
        let val_h = if compact { 46 } else { 52 };
        let val_box = PixelRect::from_xywh(x0 + w - val_w, y + 10, val_w, val_h);

        let swatch_reserve = match target {
            SliderTarget::PencilBoldness => if compact { 120 } else { 156 },
            SliderTarget::FillPercent => 68,
        };
        let txt_clip = PixelRect::new(x0, y, val_box.x0 - swatch_reserve - 6, y + 76).intersect(clip);
        self.draw_text(
            FontFace::SemiBold,
            if compact { 23.0 } else { 25.0 },
            title,
            x0 as f32,
            (y + if compact { 31 } else { 36 }) as f32,
            t.ink,
            txt_clip,
        );
        self.draw_text(
            FontFace::Regular,
            if compact { 17.5 } else { 19.0 },
            desc,
            x0 as f32,
            (y + if compact { 56 } else { 66 }) as f32,
            t.muted,
            txt_clip,
        );

        // Big high-contrast tappable Value Box on the top-right (opens numeric keypad!)
        self.fill_rect(val_box, t.paper, clip);
        self.stroke_rect(val_box, 2, t.ink, clip);
        self.fill_rect(
            PixelRect::new(val_box.x0 + 2, val_box.y0 + 2, val_box.x0 + 8, val_box.y1 - 2),
            t.accent,
            clip,
        );
        self.draw_text_centered(
            FontFace::Bold,
            if compact { 22.0 } else { 24.0 },
            value_label,
            (val_box.x0 + val_box.x1 + 6) as f32 * 0.5,
            (val_box.y0 + val_box.y1) as f32 * 0.5,
            t.ink,
            clip,
        );
        hits.push(HitRegion {
            rect: val_box,
            id: PrefClick::OpenKeypad(target),
        });

        // Live visual preview swatch right next to the numeric readout
        match target {
            SliderTarget::PencilBoldness => {
                let sw_w = if compact { 108 } else { 140 };
                let sw = PixelRect::from_xywh(val_box.x0 - sw_w - 12, y + 10, sw_w, val_h);
                self.fill_rect(sw, t.paper, clip);
                self.stroke_rect(sw, 2, t.light_rule, clip);
                let stroke_w = preview_metric.clamp(1.5, 10.0);
                self.draw_hard_segment(
                    (sw.x0 + 16) as f32,
                    (sw.y1 - 12) as f32,
                    (sw.x1 - 16) as f32,
                    (sw.y0 + 12) as f32,
                    stroke_w,
                    t.ink,
                    sw,
                );
            }
            SliderTarget::FillPercent => {
                let sw = PixelRect::from_xywh(val_box.x0 - val_h - 14, y + 10, val_h, val_h);
                self.fill_rect(sw, t.paper, clip);
                let frac = preview_metric.clamp(0.0, 1.0);
                let inner_w = (sw.width() - 4).max(1);
                let inner_h = (sw.height() - 4).max(1);
                let fill_h = ((inner_h as f32 * frac).round() as i32).clamp(1, inner_h);
                let fill_r = PixelRect::from_xywh(
                    sw.x0 + 2,
                    sw.y1 - 2 - fill_h,
                    inner_w,
                    fill_h,
                );
                self.fill_rect(fill_r, t.graphite, clip);
                self.stroke_rect(sw, 2, t.ink, clip);
            }
        }

        // Bottom precision track row: [ - ] | ====■==== | [ + ]
        let bar_y = y + if compact { 72 } else { 84 };
        let btn_h = if compact { 50 } else { 56 };
        let btn_w = if compact { 64 } else { 72 };

        let minus_r = PixelRect::from_xywh(x0, bar_y, btn_w, btn_h);
        self.stroke_rect(minus_r, 2, t.ink, clip);
        let mcx = (minus_r.x0 + minus_r.x1) / 2;
        let mcy = (minus_r.y0 + minus_r.y1) / 2;
        self.fill_rect(PixelRect::from_xywh(mcx - 11, mcy - 2, 22, 4), t.ink, clip);
        hits.push(HitRegion {
            rect: minus_r,
            id: PrefClick::SliderStep(target, -1),
        });

        let plus_r = PixelRect::from_xywh(x0 + w - btn_w, bar_y, btn_w, btn_h);
        self.stroke_rect(plus_r, 2, t.ink, clip);
        let pcx = (plus_r.x0 + plus_r.x1) / 2;
        let pcy = (plus_r.y0 + plus_r.y1) / 2;
        self.fill_rect(PixelRect::from_xywh(pcx - 11, pcy - 2, 22, 4), t.ink, clip);
        self.fill_rect(PixelRect::from_xywh(pcx - 2, pcy - 11, 4, 22), t.ink, clip);
        hits.push(HitRegion {
            rect: plus_r,
            id: PrefClick::SliderStep(target, 1),
        });

        let track_x0 = minus_r.x1 + 22;
        let track_x1 = plus_r.x0 - 22;
        let track_w = (track_x1 - track_x0).max(40);
        let rail_cy = bar_y + btn_h / 2 - 4;
        let rail = PixelRect::from_xywh(track_x0, rail_cy - 7, track_w, 14);
        self.fill_rect(rail, t.paper, clip);
        self.stroke_rect(rail, 2, t.ink, clip);

        for q in 0..=4 {
            let tx = track_x0 + (track_w * q) / 4;
            let tick_h = if q == 0 || q == 2 || q == 4 { 10 } else { 6 };
            self.draw_vline(tx, rail.y1 + 2, rail.y1 + 2 + tick_h, 2, t.muted, clip);
        }
        self.draw_text(FontFace::Medium, 16.0, min_label, track_x0 as f32, (bar_y + btn_h - 2) as f32, t.muted, clip);
        self.draw_text_right(FontFace::Medium, 16.0, max_label, track_x1 as f32, (bar_y + btn_h - 2) as f32, t.muted, clip);

        let clamped_norm = norm.clamp(0.0, 1.0);
        let thumb_cx = track_x0 + (track_w as f32 * clamped_norm).round() as i32;
        if thumb_cx > track_x0 + 2 {
            self.fill_rect(
                PixelRect::new(track_x0 + 2, rail.y0 + 2, thumb_cx, rail.y1 - 2),
                t.accent,
                clip,
            );
        }

        let thumb = PixelRect::from_xywh(thumb_cx - 17, rail_cy - 21, 34, 42);
        self.fill_rect(thumb, t.seg_active, clip);
        self.fill_rect(
            PixelRect::from_xywh(thumb_cx - 2, thumb.y0 + 8, 4, thumb.height() - 16),
            INK_WHITE,
            clip,
        );

        let track_hit = PixelRect::from_xywh(track_x0 - 14, bar_y - 4, track_w + 28, btn_h + 8);
        hits.push(HitRegion {
            rect: track_hit,
            id: PrefClick::SliderTrack(target, track_x0, track_x1),
        });

        self.draw_hline(x0, x0 + w, y + row_h - 1, 2, t.light_rule, clip);
        y + row_h
    }

    /// High-contrast numeric keypad modal for exact manual entry of slider values.
    fn render_pref_keypad_modal(
        &mut self,
        kp: &PrefKeypad,
        hits: &mut Vec<HitRegion<PrefClick>>,
        clip: PixelRect,
    ) {
        let t = self.theme;
        let sw = self.width as i32;
        let sh = self.height as i32;
        let card_w = 560;
        let card_h = 684;
        let x0 = (sw - card_w) / 2;
        let y0 = (sh - card_h) / 2;
        let card = PixelRect::from_xywh(x0, y0, card_w, card_h);

        self.fill_rect(
            PixelRect::from_xywh(x0 + 10, y0 + 10, card_w, card_h),
            t.ink,
            clip,
        );
        self.fill_rect(card, t.paper, clip);
        self.stroke_rect(card, 3, t.ink, clip);

        let hdr = PixelRect::from_xywh(x0, y0, card_w, 68);
        self.fill_rect(hdr, t.seg_active, clip);
        if t.accent != t.seg_active {
            self.fill_rect(PixelRect::new(hdr.x0, hdr.y1 - 4, hdr.x1, hdr.y1), t.accent, clip);
        }
        let (title, range_hint, unit, allow_dot) = match kp.target {
            SliderTarget::PencilBoldness => ("PENCIL BOLDNESS", "0.10 - 1.00 mm", "mm", true),
            SliderTarget::FillPercent => ("FILL AREA (%)", "5 - 100%", "%", false),
        };
        self.draw_text(FontFace::Bold, 23.0, title, (x0 + 24) as f32, (y0 + 42) as f32, INK_WHITE, clip);
        self.draw_text_right(
            FontFace::SemiBold,
            19.0,
            range_hint,
            (x0 + card_w - 24) as f32,
            (y0 + 41) as f32,
            t.on_dark_muted,
            clip,
        );

        let disp = PixelRect::from_xywh(x0 + 28, y0 + 92, card_w - 56, 82);
        self.fill_rect(disp, t.zebra, clip);
        self.stroke_rect(disp, 2, t.ink, clip);
        let shown = if kp.text.is_empty() {
            format!("0 {}", unit)
        } else if unit == "%" {
            format!("{}%", kp.text)
        } else {
            format!("{} {}", kp.text, unit)
        };
        self.draw_text_centered(
            FontFace::Bold,
            40.0,
            &shown,
            (disp.x0 + disp.x1) as f32 * 0.5,
            (disp.y0 + disp.y1) as f32 * 0.5,
            if kp.text.is_empty() { t.muted } else { t.ink },
            clip,
        );

        let grid_x0 = x0 + 28;
        let grid_y0 = disp.y1 + 20;
        let gap = 12;
        let btn_w = (card_w - 56 - gap * 2) / 3;
        let btn_h = 84;
        let rows: [[(&str, PrefClick); 3]; 4] = [
            [("1", PrefClick::KeypadChar('1')), ("2", PrefClick::KeypadChar('2')), ("3", PrefClick::KeypadChar('3'))],
            [("4", PrefClick::KeypadChar('4')), ("5", PrefClick::KeypadChar('5')), ("6", PrefClick::KeypadChar('6'))],
            [("7", PrefClick::KeypadChar('7')), ("8", PrefClick::KeypadChar('8')), ("9", PrefClick::KeypadChar('9'))],
            [
                if allow_dot {
                    (".", PrefClick::KeypadChar('.'))
                } else {
                    ("CLR", PrefClick::KeypadClear)
                },
                ("0", PrefClick::KeypadChar('0')),
                ("DEL", PrefClick::KeypadBackspace),
            ],
        ];
        for (r_idx, row) in rows.iter().enumerate() {
            for (c_idx, &(lbl, click)) in row.iter().enumerate() {
                let bx = grid_x0 + c_idx as i32 * (btn_w + gap);
                let by = grid_y0 + r_idx as i32 * (btn_h + gap);
                let br = PixelRect::from_xywh(bx, by, btn_w, btn_h);
                self.fill_rect(br, t.paper, clip);
                self.stroke_rect(br, 2, t.ink, clip);
                self.draw_text_centered(
                    FontFace::Bold,
                    if lbl.len() == 1 { 32.0 } else { 22.0 },
                    lbl,
                    (br.x0 + br.x1) as f32 * 0.5,
                    (br.y0 + br.y1) as f32 * 0.5,
                    t.ink,
                    clip,
                );
                hits.push(HitRegion { rect: br, id: click });
            }
        }

        let act_y = grid_y0 + 4 * (btn_h + gap) + 8;
        let half_w = (card_w - 56 - gap) / 2;
        let cancel_r = PixelRect::from_xywh(grid_x0, act_y, half_w, 66);
        self.stroke_rect(cancel_r, 2, t.ink, clip);
        self.draw_text_centered(
            FontFace::SemiBold,
            24.0,
            "Cancel",
            (cancel_r.x0 + cancel_r.x1) as f32 * 0.5,
            (cancel_r.y0 + cancel_r.y1) as f32 * 0.5,
            t.ink,
            clip,
        );
        hits.push(HitRegion {
            rect: cancel_r,
            id: PrefClick::KeypadCancel,
        });

        let apply_r = PixelRect::from_xywh(grid_x0 + half_w + gap, act_y, half_w, 66);
        self.fill_rect(apply_r, t.accent, clip);
        self.draw_text_centered(
            FontFace::Bold,
            24.0,
            "Apply",
            (apply_r.x0 + apply_r.x1) as f32 * 0.5,
            (apply_r.y0 + apply_r.y1) as f32 * 0.5,
            INK_WHITE,
            clip,
        );
        hits.push(HitRegion {
            rect: apply_r,
            id: PrefClick::KeypadApply,
        });
    }

    /// Settings & App Reset modal: reset current tab, reset all settings, or Factory Reset
    /// (with an unchecked-by-default checkbox controlling whether Statistics & Solved History are wiped).
    fn render_settings_reset_modal(
        &mut self,
        active_tab: PrefsTab,
        modal: SettingsResetModal,
        hits: &mut Vec<HitRegion<PrefClick>>,
        clip: PixelRect,
    ) {
        let t = self.theme;
        let sw = self.width as i32;
        let sh = self.height as i32;
        let box_w = 668.min(sw - 72);
        let box_h = 546;
        let x0 = (sw - box_w) / 2;
        let y0 = (sh - box_h) / 2;
        let rect = PixelRect::from_xywh(x0, y0, box_w, box_h);
        self.fill_rect(rect, t.paper, clip);
        self.stroke_rect(rect, 4, t.ink, clip);

        self.draw_text(
            FontFace::Bold,
            28.0,
            "Reset Settings & App",
            (x0 + 30) as f32,
            (y0 + 52) as f32,
            t.ink,
            clip,
        );
        let close_r = PixelRect::from_xywh(rect.x1 - 76, y0 + 16, 54, 52);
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
            id: PrefClick::CloseResetModal,
        });
        self.draw_hline(x0, rect.x1, y0 + 82, 2, t.ink, clip);

        // Option 1: Reset current tab only
        let tab_r = PixelRect::from_xywh(x0 + 28, y0 + 104, box_w - 56, 88);
        self.fill_rect(tab_r, t.seg_active, clip);
        self.draw_text(
            FontFace::Bold,
            24.0,
            &format!("Reset {} Tab Only", active_tab.label()),
            (tab_r.x0 + 22) as f32,
            (tab_r.y0 + 38) as f32,
            INK_WHITE,
            clip,
        );
        self.draw_text(
            FontFace::Regular,
            18.0,
            "Restores defaults on this page and keeps all other tabs untouched",
            (tab_r.x0 + 22) as f32,
            (tab_r.y0 + 67) as f32,
            t.on_dark_muted,
            clip,
        );
        hits.push(HitRegion {
            rect: tab_r,
            id: PrefClick::ResetTabDefaults,
        });

        // Option 2: Reset all settings (two-tap confirm)
        let all_r = PixelRect::from_xywh(x0 + 28, y0 + 208, box_w - 56, 88);
        if modal.confirm_all_settings {
            self.fill_rect(all_r, t.alert, clip);
        } else {
            self.stroke_rect(all_r, 2, t.ink, clip);
        }
        self.draw_text(
            FontFace::Bold,
            24.0,
            if modal.confirm_all_settings {
                "Tap Again to Reset All Settings"
            } else {
                "Reset All Settings"
            },
            (all_r.x0 + 22) as f32,
            (all_r.y0 + 38) as f32,
            if modal.confirm_all_settings { INK_WHITE } else { t.ink },
            clip,
        );
        self.draw_text(
            FontFace::Regular,
            18.0,
            "Restores Pen, Grid, Buttons, and Style preferences to defaults",
            (all_r.x0 + 22) as f32,
            (all_r.y0 + 67) as f32,
            if modal.confirm_all_settings { t.on_dark_muted } else { t.muted },
            clip,
        );
        hits.push(HitRegion {
            rect: all_r,
            id: PrefClick::ResetAllDefaults,
        });

        // Divider before Factory Reset section
        self.draw_hline(x0 + 28, rect.x1 - 28, y0 + 318, 2, t.light_rule, clip);

        // Checkbox (unchecked by default): Also wipe Statistics & Solved History
        let cb_row = PixelRect::from_xywh(x0 + 28, y0 + 336, box_w - 56, 66);
        let cb = PixelRect::from_xywh(cb_row.x0 + 4, cb_row.y0 + 18, 30, 30);
        if modal.wipe_history {
            self.fill_rect(cb, t.alert, clip);
            self.draw_text_centered(
                FontFace::Bold,
                22.0,
                "×",
                (cb.x0 + cb.x1) as f32 * 0.5,
                (cb.y0 + cb.y1) as f32 * 0.5,
                INK_WHITE,
                clip,
            );
        } else {
            self.stroke_rect(cb, 2, t.ink, clip);
        }
        self.draw_text(
            FontFace::SemiBold,
            21.0,
            "Also wipe Statistics & Solved History",
            (cb.x1 + 16) as f32,
            (cb_row.y0 + 32) as f32,
            t.ink,
            cb_row,
        );
        self.draw_text(
            FontFace::Regular,
            17.0,
            "Unchecked by default — preserves your solve records & best times",
            (cb.x1 + 16) as f32,
            (cb_row.y0 + 56) as f32,
            t.muted,
            cb_row,
        );
        hits.push(HitRegion {
            rect: cb_row,
            id: PrefClick::ToggleFactoryWipeHistory,
        });

        // Option 3: Factory Reset App (two-tap confirm)
        let fac_r = PixelRect::from_xywh(x0 + 28, y0 + 422, box_w - 56, 94);
        if modal.confirm_factory {
            self.fill_rect(fac_r, t.alert, clip);
        } else {
            self.stroke_rect(fac_r, 2, t.ink, clip);
        }
        self.draw_text(
            FontFace::Bold,
            24.0,
            if modal.confirm_factory {
                "Tap Again to Factory Reset App"
            } else {
                "Factory Reset App"
            },
            (fac_r.x0 + 22) as f32,
            (fac_r.y0 + 40) as f32,
            if modal.confirm_factory { INK_WHITE } else { t.ink },
            clip,
        );
        self.draw_text(
            FontFace::Regular,
            18.0,
            if modal.wipe_history {
                "Clears EVERYTHING: sheets, downloads, folders, settings & stats"
            } else {
                "Clears sheets, downloads, folders & settings; keeps stats & history"
            },
            (fac_r.x0 + 22) as f32,
            (fac_r.y0 + 70) as f32,
            if modal.confirm_factory { t.on_dark_muted } else { t.muted },
            clip,
        );
        hits.push(HitRegion {
            rect: fac_r,
            id: PrefClick::FactoryResetApp,
        });
    }

    /// Exact screen rectangle of the centered Frontlight modal (used for targeted E-Ink updates).
    pub fn frontlight_modal_rect(screen: ScreenSize, has_warmth: bool) -> PixelRect {
        let sw = screen.w as i32;
        let sh = screen.h as i32;
        let box_w = 720.min(sw - 72);
        let box_h = if has_warmth { 450 } else { 310 };
        let x0 = (sw - box_w) / 2;
        let y0 = (sh - box_h) / 2;
        PixelRect::from_xywh(x0, y0, box_w, box_h)
    }

    /// Centered Frontlight Brightness & Warmth (ComfortLight PRO) overlay with quick Sleep button.
    pub fn render_frontlight_modal(
        &mut self,
        fl: FrontlightState,
    ) -> Vec<HitRegion<LightModalClick>> {
        let t = self.theme;
        let full = self.full_rect();
        let rect = Self::frontlight_modal_rect(self.screen_size(), fl.has_warmth);
        let x0 = rect.x0;
        let y0 = rect.y0;
        let box_w = rect.width();
        self.fill_rect(rect, t.paper, full);
        self.stroke_rect(rect, 4, t.ink, full);

        let mut hits = Vec::new();
        self.draw_text(
            FontFace::Bold,
            28.0,
            "Frontlight",
            (x0 + 30) as f32,
            (y0 + 52) as f32,
            t.ink,
            full,
        );
        let close_r = PixelRect::from_xywh(rect.x1 - 76, y0 + 16, 54, 52);
        self.stroke_rect(close_r, 2, t.ink, full);
        self.draw_text_centered(
            FontFace::Bold,
            26.0,
            "×",
            (close_r.x0 + close_r.x1) as f32 * 0.5,
            (close_r.y0 + close_r.y1) as f32 * 0.5,
            t.ink,
            full,
        );
        hits.push(HitRegion {
            rect: close_r,
            id: LightModalClick::Close,
        });
        self.draw_hline(x0, rect.x1, y0 + 82, 2, t.ink, full);

        let mut cy = y0 + 104;
        // 1. Brightness row
        self.draw_text(
            FontFace::SemiBold,
            24.0,
            "Brightness",
            (x0 + 30) as f32,
            (cy + 24) as f32,
            t.ink,
            full,
        );
        let off_r = PixelRect::from_xywh(rect.x1 - 216, cy - 4, 88, 42);
        if fl.brightness == 0 {
            self.fill_rect(off_r, t.seg_active, full);
        } else {
            self.stroke_rect(off_r, 2, t.ink, full);
        }
        self.draw_text_centered(
            FontFace::Bold,
            19.0,
            "Off",
            (off_r.x0 + off_r.x1) as f32 * 0.5,
            (off_r.y0 + off_r.y1) as f32 * 0.5,
            if fl.brightness == 0 { INK_WHITE } else { t.ink },
            full,
        );
        hits.push(HitRegion {
            rect: off_r,
            id: LightModalClick::BrightnessOff,
        });
        self.draw_text_right(
            FontFace::Bold,
            24.0,
            &format!("{}%", fl.brightness),
            (rect.x1 - 30) as f32,
            (cy + 24) as f32,
            t.ink,
            full,
        );

        let row_y = cy + 48;
        let btn_w = 56;
        let btn_h = 52;
        let minus_r = PixelRect::from_xywh(x0 + 30, row_y, btn_w, btn_h);
        let plus_r = PixelRect::from_xywh(rect.x1 - 30 - btn_w, row_y, btn_w, btn_h);
        self.stroke_rect(minus_r, 2, t.ink, full);
        self.draw_text_centered(
            FontFace::Bold,
            30.0,
            "-",
            (minus_r.x0 + minus_r.x1) as f32 * 0.5,
            (minus_r.y0 + minus_r.y1) as f32 * 0.5 - 2.0,
            t.ink,
            full,
        );
        hits.push(HitRegion {
            rect: minus_r,
            id: LightModalClick::BrightnessStep(-5),
        });
        self.stroke_rect(plus_r, 2, t.ink, full);
        self.draw_text_centered(
            FontFace::Bold,
            28.0,
            "+",
            (plus_r.x0 + plus_r.x1) as f32 * 0.5,
            (plus_r.y0 + plus_r.y1) as f32 * 0.5 - 1.0,
            t.ink,
            full,
        );
        hits.push(HitRegion {
            rect: plus_r,
            id: LightModalClick::BrightnessStep(5),
        });

        let tr_x0 = minus_r.x1 + 20;
        let tr_x1 = plus_r.x0 - 20;
        self.draw_light_slider_track(tr_x0, tr_x1, row_y + btn_h / 2, fl.brightness as f32 / 100.0, full);
        hits.push(HitRegion {
            rect: PixelRect::new(tr_x0 - 8, row_y - 4, tr_x1 + 8, row_y + btn_h + 4),
            id: LightModalClick::BrightnessTrack(tr_x0, tr_x1),
        });
        cy += 132;

        // 2. ComfortLight PRO Warmth row
        if fl.has_warmth {
            self.draw_hline(x0 + 30, rect.x1 - 30, cy - 10, 1, t.light_rule, full);
            cy += 8;
            self.draw_text(
                FontFace::SemiBold,
                24.0,
                "Warmth",
                (x0 + 30) as f32,
                (cy + 24) as f32,
                t.ink,
                full,
            );
            self.draw_text_right(
                FontFace::Bold,
                24.0,
                &format!("{}%", fl.warmth),
                (rect.x1 - 30) as f32,
                (cy + 24) as f32,
                t.ink,
                full,
            );

            let w_y = cy + 48;
            let w_minus = PixelRect::from_xywh(x0 + 30, w_y, btn_w, btn_h);
            let w_plus = PixelRect::from_xywh(rect.x1 - 30 - btn_w, w_y, btn_w, btn_h);
            self.stroke_rect(w_minus, 2, t.ink, full);
            self.draw_text_centered(
                FontFace::Bold,
                30.0,
                "-",
                (w_minus.x0 + w_minus.x1) as f32 * 0.5,
                (w_minus.y0 + w_minus.y1) as f32 * 0.5 - 2.0,
                t.ink,
                full,
            );
            hits.push(HitRegion {
                rect: w_minus,
                id: LightModalClick::WarmthStep(-10),
            });
            self.stroke_rect(w_plus, 2, t.ink, full);
            self.draw_text_centered(
                FontFace::Bold,
                28.0,
                "+",
                (w_plus.x0 + w_plus.x1) as f32 * 0.5,
                (w_plus.y0 + w_plus.y1) as f32 * 0.5 - 1.0,
                t.ink,
                full,
            );
            hits.push(HitRegion {
                rect: w_plus,
                id: LightModalClick::WarmthStep(10),
            });

            self.draw_light_slider_track(tr_x0, tr_x1, w_y + btn_h / 2, fl.warmth as f32 / 100.0, full);
            hits.push(HitRegion {
                rect: PixelRect::new(tr_x0 - 8, w_y - 4, tr_x1 + 8, w_y + btn_h + 4),
                id: LightModalClick::WarmthTrack(tr_x0, tr_x1),
            });
        }

        // Bottom row: Sleep Now + Done
        let act_y = rect.y1 - 82;
        let gap = 16;
        let half_w = (box_w - 60 - gap) / 2;
        let sleep_r = PixelRect::from_xywh(x0 + 30, act_y, half_w, 56);
        self.stroke_rect(sleep_r, 2, t.ink, full);
        self.draw_text_centered(
            FontFace::SemiBold,
            22.0,
            "Sleep Now",
            (sleep_r.x0 + sleep_r.x1) as f32 * 0.5,
            (sleep_r.y0 + sleep_r.y1) as f32 * 0.5,
            t.ink,
            full,
        );
        hits.push(HitRegion {
            rect: sleep_r,
            id: LightModalClick::SleepNow,
        });

        let done_r = PixelRect::from_xywh(sleep_r.x1 + gap, act_y, half_w, 56);
        self.fill_rect(done_r, t.seg_active, full);
        self.draw_text_centered(
            FontFace::Bold,
            22.0,
            "Done",
            (done_r.x0 + done_r.x1) as f32 * 0.5,
            (done_r.y0 + done_r.y1) as f32 * 0.5,
            INK_WHITE,
            full,
        );
        hits.push(HitRegion {
            rect: done_r,
            id: LightModalClick::Close,
        });

        hits
    }

    fn draw_light_slider_track(&mut self, x0: i32, x1: i32, cy: i32, norm: f32, clip: PixelRect) {
        let t = self.theme;
        let norm = norm.clamp(0.0, 1.0);
        let track = PixelRect::new(x0, cy - 6, x1, cy + 6);
        self.stroke_rect(track, 2, t.ink, clip);
        let knob_x = x0 + ((x1 - x0) as f32 * norm).round() as i32;
        if knob_x > x0 + 2 {
            self.fill_rect(PixelRect::new(x0 + 2, cy - 4, knob_x, cy + 4), t.accent, clip);
        }
        let knob = PixelRect::from_xywh(knob_x - 14, cy - 20, 28, 40);
        self.fill_rect(knob, t.seg_active, clip);
        self.draw_vline(knob_x, cy - 11, cy + 11, 2, INK_WHITE, clip);
    }
    pub(crate) fn fit_text_width(
        &mut self,
        face: FontFace,
        px: f32,
        text: &str,
        max_w: f32,
    ) -> String {
        if self.measure_text(face, px, text) <= max_w {
            return text.to_string();
        }
        let mut chars: Vec<char> = text.chars().collect();
        while chars.len() > 1 {
            chars.pop();
            let mut cand: String = chars.iter().collect();
            while cand.ends_with(' ') && chars.len() > 1 {
                chars.pop();
                cand.pop();
            }
            cand.push_str("...");
            if self.measure_text(face, px, &cand) <= max_w {
                return cand;
            }
        }
        chars.into_iter().collect()
    }
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
fn fmt_usize(mut n: usize, buf: &mut [u8; 20]) -> &str {
    let mut i = buf.len();
    if n == 0 {
        i -= 1;
        buf[i] = b'0';
    } else {
        while n > 0 {
            i -= 1;
            buf[i] = b'0' + (n % 10) as u8;
            n /= 10;
        }
    }
    std::str::from_utf8(&buf[i..]).unwrap_or("")
}

#[inline]
fn get_or_rasterize_glyph<'a>(
    fonts: &[Font; 6],
    cache: &'a mut HashMap<(FontFace, u16, char), CachedGlyph>,
    face: FontFace,
    px: f32,
    ch: char,
) -> &'a CachedGlyph {
    let key_px = (px.round().clamp(8.0, 128.0)) as u16;
    let key = (face, key_px, ch);
    if !cache.contains_key(&key) {
        // Bound glyph cache memory across arbitrary pinch-zoom levels on embedded hardware.
        if cache.len() >= 2048 {
            cache.clear();
        }
        let font = match face {
            FontFace::Regular => &fonts[0],
            FontFace::Medium => &fonts[1],
            FontFace::SemiBold => &fonts[2],
            FontFace::Bold => &fonts[3],
            FontFace::CondSemiBold => &fonts[4],
            FontFace::CondBold => &fonts[5],
        };
        let (metrics, bitmap) = font.rasterize(ch, key_px as f32);
        cache.insert(key, CachedGlyph { metrics, bitmap });
    }
    cache.get(&key).unwrap()
}

#[inline]
fn effective_nib_width(base: f32, pressure: f32, prefs: &Preferences) -> f32 {
    if prefs.pressure_sensitivity {
        let factor = 0.80 + pressure.clamp(0.0, 1.0) * 0.55;
        (base * factor).max(1.0)
    } else {
        base.max(1.0)
    }
}

#[inline]
fn blend_rgb(dst: Rgb, src: Rgb, alpha: u8) -> Rgb {
    let a = alpha as u32;
    let inv = 255 - a;
    Rgb(
        ((dst.0 as u32 * inv + src.0 as u32 * a + 127) / 255) as u8,
        ((dst.1 as u32 * inv + src.1 as u32 * a + 127) / 255) as u8,
        ((dst.2 as u32 * inv + src.2 as u32 * a + 127) / 255) as u8,
    )
}

pub(crate) fn truncate_label(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max_chars {
            out.push_str("...");
            break;
        }
        out.push(ch);
    }
    out
}

pub(crate) fn truncate_tail(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    let skip = count - max_chars + 3;
    let tail: String = s.chars().skip(skip).collect();
    format!("...{}", tail)
}
