use crate::prefs::DesignStyle;
use crate::puzzle::Puzzle;
use crate::stroke::{Bounds, StrokePoint};

/// Canonical Kobo Libra Colour portrait dimensions (300 PPI monochrome).
pub const PAGE_W: u32 = 1264;
pub const PAGE_H: u32 = 1680;

/// Canonical screen orientation matching FBInk's 4 hardware rotation slots on Kobo Libra Colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    /// Portrait Upright (`1264 × 1680`, Monza physical buttons on RIGHT).
    Ur,
    /// Landscape Right / Clockwise (`1680 × 1264`, Monza physical buttons on BOTTOM).
    Cw,
    /// Portrait Inverted (`1264 × 1680`, Monza physical buttons on LEFT).
    Ud,
    /// Landscape Left / Counter-Clockwise (`1680 × 1264`, Monza physical buttons on TOP).
    Ccw,
}

impl Orientation {
    pub const ALL: [Self; 4] = [Self::Ur, Self::Cw, Self::Ud, Self::Ccw];

    pub fn is_landscape(self) -> bool {
        matches!(self, Self::Cw | Self::Ccw)
    }

    pub fn is_portrait(self) -> bool {
        matches!(self, Self::Ur | Self::Ud)
    }

    pub fn screen_size(self) -> ScreenSize {
        if self.is_landscape() {
            ScreenSize::LANDSCAPE
        } else {
            ScreenSize::PORTRAIT
        }
    }

    pub fn next_cw(self) -> Self {
        match self {
            Self::Ur => Self::Cw,
            Self::Cw => Self::Ud,
            Self::Ud => Self::Ccw,
            Self::Ccw => Self::Ur,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ur => "Portrait",
            Self::Cw => "Landscape",
            Self::Ud => "Portrait 180°",
            Self::Ccw => "Landscape 180°",
        }
    }
}

/// Dynamic framebuffer viewport size (`1264 × 1680` Portrait or `1680 × 1264` Landscape).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenSize {
    pub w: u32,
    pub h: u32,
}

impl ScreenSize {
    pub const PORTRAIT: Self = Self {
        w: PAGE_W,
        h: PAGE_H,
    };
    pub const LANDSCAPE: Self = Self {
        w: PAGE_H,
        h: PAGE_W,
    };

    #[inline]
    pub fn is_landscape(self) -> bool {
        self.w > self.h
    }

    #[inline]
    pub fn full_rect(self) -> PixelRect {
        PixelRect::new(0, 0, self.w as i32, self.h as i32)
    }
}

impl Default for ScreenSize {
    fn default() -> Self {
        Self::PORTRAIT
    }
}

/// Integer pixel rectangle in framebuffer / page space (half-open [x0, x1) x [y0, y1)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl PixelRect {
    pub fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    pub fn from_xywh(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self {
            x0: x,
            y0: y,
            x1: x + w,
            y1: y + h,
        }
    }

    pub fn full(screen: ScreenSize) -> Self {
        Self {
            x0: 0,
            y0: 0,
            x1: screen.w as i32,
            y1: screen.h as i32,
        }
    }

    pub fn width(self) -> i32 {
        (self.x1 - self.x0).max(0)
    }

    pub fn height(self) -> i32 {
        (self.y1 - self.y0).max(0)
    }

    pub fn is_empty(self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x0 as f32 && x < self.x1 as f32 && y >= self.y0 as f32 && y < self.y1 as f32
    }

    pub fn clamp_to(self, screen: ScreenSize) -> Self {
        Self {
            x0: self.x0.clamp(0, screen.w as i32),
            y0: self.y0.clamp(0, screen.h as i32),
            x1: self.x1.clamp(0, screen.w as i32),
            y1: self.y1.clamp(0, screen.h as i32),
        }
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    pub fn intersect(self, other: Self) -> Self {
        Self {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }

    pub fn expand(self, pad: i32) -> Self {
        Self {
            x0: self.x0 - pad,
            y0: self.y0 - pad,
            x1: self.x1 + pad,
            y1: self.y1 + pad,
        }
    }
}

/// Layout geometry for a puzzle page, adapting cleanly across Instrument / Paperback / Pocket
/// and both Portrait (`1264 × 1680`) and Landscape (`1680 × 1264`) viewports.
#[derive(Debug, Clone, Copy)]
pub struct PuzzleLayout {
    pub style: DesignStyle,
    pub screen: ScreenSize,
    /// Height of top bar (`84 px` Portrait / `68 px` Landscape in Instrument, `0` in Paperback / Pocket).
    pub header_h: i32,
    /// Height of bottom chrome band (`0` in Instrument, `86/90 px` Portrait or `72/76 px` Landscape in Paperback / Pocket).
    pub footer_h: i32,
    /// Interactive back/index button target on the puzzle screen.
    pub back_hit_rect: PixelRect,
    /// Interactive menu button target on the puzzle screen.
    pub menu_hit_rect: PixelRect,
    /// Outer top-left of the entire puzzle block (including clue margins).
    pub block_x: i32,
    pub block_y: i32,
    pub row_clue_w: i32,
    pub col_clue_h: i32,
    /// Exact integer cell size in page pixels (guarantees crisp 300 PPI grid lines).
    pub cell_size: i32,
    pub cols: usize,
    pub rows: usize,
    pub grid_rect: PixelRect,
    pub preview_rect: PixelRect,
    pub clue_font_px: f32,
    pub row_clue_pitch: f32,
    pub col_clue_pitch: f32,
}

impl PuzzleLayout {
    pub fn compute(puzzle: &Puzzle, style: DesignStyle) -> Self {
        Self::compute_for(puzzle, style, ScreenSize::PORTRAIT)
    }

    pub fn compute_for(puzzle: &Puzzle, style: DesignStyle, screen: ScreenSize) -> Self {
        let sw = screen.w as i32;
        let sh = screen.h as i32;
        let landscape = screen.is_landscape();

        let (header_h, footer_h, margin_x, margin_top, margin_bottom, back_hit_rect, menu_hit_rect) =
            match (style, landscape) {
                (DesignStyle::Instrument, false) => (
                    84,
                    0,
                    34,
                    84 + 24,
                    80,
                    PixelRect::from_xywh(0, 0, 200, 84),
                    PixelRect::from_xywh(sw - 184, 0, 184, 84),
                ),
                (DesignStyle::Instrument, true) => (
                    68,
                    0,
                    40,
                    68 + 16,
                    36,
                    PixelRect::from_xywh(0, 0, 200, 68),
                    PixelRect::from_xywh(sw - 184, 0, 184, 68),
                ),
                (DesignStyle::Paperback, false) => (
                    0,
                    86,
                    36,
                    40,
                    96,
                    PixelRect::from_xywh(16, sh - 86, 220, 86),
                    PixelRect::from_xywh(sw - 236, sh - 86, 220, 86),
                ),
                (DesignStyle::Paperback, true) => (
                    0,
                    72,
                    40,
                    24,
                    80,
                    PixelRect::from_xywh(16, sh - 72, 220, 72),
                    PixelRect::from_xywh(sw - 236, sh - 72, 220, 72),
                ),
                (DesignStyle::Pocket, false) => (
                    0,
                    90,
                    34,
                    36,
                    102,
                    PixelRect::from_xywh(16, sh - 90, 224, 88),
                    PixelRect::from_xywh(sw - 240, sh - 90, 224, 88),
                ),
                (DesignStyle::Pocket, true) => (
                    0,
                    76,
                    40,
                    22,
                    84,
                    PixelRect::from_xywh(16, sh - 76, 224, 74),
                    PixelRect::from_xywh(sw - 240, sh - 76, 224, 74),
                ),
            };

        let index_tick_pad = 28;
        let avail_w = (sw - margin_x * 2 - index_tick_pad).max(300) as f32;
        let avail_h = (sh - margin_top - margin_bottom - index_tick_pad).max(300) as f32;

        let max_row_clues = puzzle.max_row_clue_len().max(2) as f32;
        let max_col_clues = puzzle.max_col_clue_len().max(2) as f32;

        // Tight condensed grotesque clue pitch lets the playable squares grow meaningfully larger!
        let row_clue_factor = (max_row_clues * 0.62 + 0.42).max(2.0);
        let col_clue_factor = (max_col_clues * 0.68 + 0.42).max(2.0);

        let cell_w = avail_w / (puzzle.width as f32 + row_clue_factor);
        let cell_h = avail_h / (puzzle.height as f32 + col_clue_factor);
        // Allow cell_size down to 6 px so giant puzzles up to 100x100 fit completely at 1.0x
        // without clipping off-screen (normal 5x5..45x45 puzzles are unaffected!).
        let mut cell_size = cell_w.min(cell_h).clamp(6.0, 108.0).floor() as i32;

        let (mut row_clue_pitch, mut col_clue_pitch, mut row_clue_w, mut col_clue_h, mut grid_w, mut grid_h);
        loop {
            row_clue_pitch = (cell_size as f32 * 0.62).clamp(6.0, 52.0);
            col_clue_pitch = (cell_size as f32 * 0.68).clamp(6.5, 54.0);

            row_clue_w = ((max_row_clues * row_clue_pitch + cell_size as f32 * 0.36).ceil() as i32)
                .max(cell_size * 2);
            col_clue_h = ((max_col_clues * col_clue_pitch + cell_size as f32 * 0.36).ceil() as i32)
                .max(cell_size * 2);

            grid_w = cell_size * puzzle.width as i32;
            grid_h = cell_size * puzzle.height as i32;

            if cell_size <= 6
                || ((row_clue_w + grid_w) as f32 <= avail_w
                    && (col_clue_h + grid_h) as f32 <= avail_h)
            {
                break;
            }
            cell_size -= 1;
        }

        let total_w = row_clue_w + grid_w;
        let total_h = col_clue_h + grid_h;

        let block_x = ((sw - total_w - index_tick_pad / 2) / 2).max(margin_x / 2);
        let block_y = margin_top + (((sh - margin_top - margin_bottom - total_h) / 2).max(0));

        let grid_x = block_x + row_clue_w;
        let grid_y = block_y + col_clue_h;

        let grid_rect = PixelRect::from_xywh(grid_x, grid_y, grid_w, grid_h);
        let preview_rect = PixelRect::from_xywh(block_x, block_y, row_clue_w, col_clue_h);

        let clue_font_px = (cell_size as f32 * 0.56).clamp(8.0, 38.0);

        Self {
            style,
            screen,
            header_h,
            footer_h,
            back_hit_rect,
            menu_hit_rect,
            block_x,
            block_y,
            row_clue_w,
            col_clue_h,
            cell_size,
            cols: puzzle.width,
            rows: puzzle.height,
            grid_rect,
            preview_rect,
            clue_font_px,
            row_clue_pitch,
            col_clue_pitch,
        }
    }

    pub fn body_clip(&self) -> PixelRect {
        PixelRect::new(
            0,
            self.header_h,
            self.screen.w as i32,
            self.screen.h as i32 - self.footer_h,
        )
    }

    pub fn cell_rect(&self, row: usize, col: usize) -> PixelRect {
        let x = self.grid_rect.x0 + col as i32 * self.cell_size;
        let y = self.grid_rect.y0 + row as i32 * self.cell_size;
        PixelRect::from_xywh(x, y, self.cell_size, self.cell_size)
    }

    pub fn cell_center(&self, row: usize, col: usize) -> (f32, f32) {
        let x = self.grid_rect.x0 as f32 + (col as f32 + 0.5) * self.cell_size as f32;
        let y = self.grid_rect.y0 as f32 + (row as f32 + 0.5) * self.cell_size as f32;
        (x, y)
    }

    pub fn page_to_cell(&self, px: f32, py: f32) -> Option<(usize, usize)> {
        if !self.grid_rect.contains(px, py) {
            return None;
        }
        let col = ((px - self.grid_rect.x0 as f32) / self.cell_size as f32).floor() as isize;
        let row = ((py - self.grid_rect.y0 as f32) / self.cell_size as f32).floor() as isize;
        if row >= 0 && col >= 0 && (row as usize) < self.rows && (col as usize) < self.cols {
            Some((row as usize, col as usize))
        } else {
            None
        }
    }

    pub fn grid_to_cell(&self, gx: f32, gy: f32) -> Option<(usize, usize)> {
        if gx < 0.0 || gy < 0.0 {
            return None;
        }
        let col = gx.floor() as usize;
        let row = gy.floor() as usize;
        if row < self.rows && col < self.cols {
            Some((row, col))
        } else {
            None
        }
    }

    pub fn cell_local_uv(&self, row: usize, col: usize, px: f32, py: f32) -> (f32, f32) {
        let s = self.cell_size as f32;
        let u = (px - (self.grid_rect.x0 + col as i32 * self.cell_size) as f32) / s;
        let v = (py - (self.grid_rect.y0 + row as i32 * self.cell_size) as f32) / s;
        (u, v)
    }

    /// Converts layout page pixels `(px, py)` to canonical orientation-independent grid units
    /// where `(0.0, 0.0)` is `grid_rect` top-left and `1.0` equals one cell width/height.
    #[inline]
    pub fn page_to_grid(&self, px: f32, py: f32) -> (f32, f32) {
        let s = self.cell_size.max(1) as f32;
        (
            (px - self.grid_rect.x0 as f32) / s,
            (py - self.grid_rect.y0 as f32) / s,
        )
    }

    /// Converts canonical grid units `(gx, gy)` back to current layout page pixels `(px, py)`.
    #[inline]
    pub fn grid_to_page(&self, gx: f32, gy: f32) -> (f32, f32) {
        let s = self.cell_size as f32;
        (
            self.grid_rect.x0 as f32 + gx * s,
            self.grid_rect.y0 as f32 + gy * s,
        )
    }

    #[inline]
    pub fn page_point_to_grid(&self, pt: StrokePoint) -> StrokePoint {
        let (gx, gy) = self.page_to_grid(pt.x, pt.y);
        StrokePoint::new(gx, gy, pt.pressure)
    }

    #[inline]
    pub fn grid_point_to_page(&self, pt: StrokePoint) -> StrokePoint {
        let (px, py) = self.grid_to_page(pt.x, pt.y);
        StrokePoint::new(px, py, pt.pressure)
    }

    #[inline]
    pub fn grid_bounds_to_page(&self, b: Bounds) -> Bounds {
        let (x0, y0) = self.grid_to_page(b.min_x, b.min_y);
        let (x1, y1) = self.grid_to_page(b.max_x, b.max_y);
        Bounds {
            min_x: x0,
            min_y: y0,
            max_x: x1,
            max_y: y1,
        }
    }
}

/// Camera zoom & pan over the puzzle page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
        }
    }
}

impl Viewport {
    pub fn is_zoomed(self) -> bool {
        self.zoom > 1.01
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn page_to_screen(self, px: f32, py: f32, header_h: i32) -> (f32, f32) {
        if !self.is_zoomed() {
            return (px, py);
        }
        let sx = (px - self.pan_x) * self.zoom;
        let sy = header_h as f32 + (py - header_h as f32 - self.pan_y) * self.zoom;
        (sx, sy)
    }

    pub fn screen_to_page(self, sx: f32, sy: f32, header_h: i32) -> (f32, f32) {
        if !self.is_zoomed() {
            return (sx, sy);
        }
        let px = self.pan_x + sx / self.zoom;
        let py = header_h as f32 + self.pan_y + (sy - header_h as f32) / self.zoom;
        (px, py)
    }

    pub fn zoom_around(
        &mut self,
        factor: f32,
        anchor_sx: f32,
        anchor_sy: f32,
        header_h: i32,
        footer_h: i32,
        screen: ScreenSize,
    ) {
        let (page_x, page_y) = self.screen_to_page(anchor_sx, anchor_sy, header_h);
        let next_zoom = (self.zoom * factor).clamp(1.0, 4.5);
        self.zoom = next_zoom;
        if !self.is_zoomed() {
            self.reset();
            return;
        }
        self.pan_x = page_x - anchor_sx / self.zoom;
        self.pan_y = (page_y - header_h as f32) - (anchor_sy - header_h as f32) / self.zoom;
        self.clamp(header_h, footer_h, screen);
    }

    pub fn pan_by_screen_delta(
        &mut self,
        dsx: f32,
        dsy: f32,
        header_h: i32,
        footer_h: i32,
        screen: ScreenSize,
    ) {
        if !self.is_zoomed() {
            return;
        }
        self.pan_x -= dsx / self.zoom;
        self.pan_y -= dsy / self.zoom;
        self.clamp(header_h, footer_h, screen);
    }

    pub fn clamp(&mut self, header_h: i32, footer_h: i32, screen: ScreenSize) {
        if !self.is_zoomed() {
            self.reset();
            return;
        }
        let sw = screen.w as f32;
        let usable_h = (screen.h as i32 - header_h - footer_h) as f32;
        let view_w = sw / self.zoom;
        let view_h = usable_h / self.zoom;
        let max_pan_x = (sw - view_w).max(0.0);
        let max_pan_y = (usable_h - view_h).max(0.0);
        self.pan_x = self.pan_x.clamp(0.0, max_pan_x);
        self.pan_y = self.pan_y.clamp(0.0, max_pan_y);
    }
}
