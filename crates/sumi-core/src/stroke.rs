use serde::{Deserialize, Serialize};

/// A single sampled point along a freehand stylus stroke.
///
/// Saved `Stroke` coordinates live in canonical orientation-independent **grid space**
/// where `(0.0, 0.0)` is `grid_rect` top-left and `1.0` equals one cell width/height
/// (negative coordinates naturally cover the row & column clue margins), so freehand
/// notes stay pixel-locked across 4-way Portrait ↔ Landscape rotations and style switches.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StrokePoint {
    pub x: f32,
    pub y: f32,
    /// Normalized stylus pressure in [0.0, 1.0]. Defaults to 0.55 for mouse/non-pressure input.
    pub pressure: f32,
}

impl StrokePoint {
    pub fn new(x: f32, y: f32, pressure: f32) -> Self {
        Self {
            x,
            y,
            pressure: pressure.clamp(0.0, 1.0),
        }
    }

    pub fn dist(self, other: Self) -> f32 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        (dx * dx + dy * dy).sqrt()
    }
}

/// Axis-aligned floating-point bounds in page coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
}

impl Bounds {
    pub fn from_point(p: StrokePoint) -> Self {
        Self {
            min_x: p.x,
            min_y: p.y,
            max_x: p.x,
            max_y: p.y,
        }
    }

    pub fn include(&mut self, p: StrokePoint) {
        self.min_x = self.min_x.min(p.x);
        self.min_y = self.min_y.min(p.y);
        self.max_x = self.max_x.max(p.x);
        self.max_y = self.max_y.max(p.y);
    }

    pub fn width(self) -> f32 {
        (self.max_x - self.min_x).max(0.0)
    }

    pub fn height(self) -> f32 {
        (self.max_y - self.min_y).max(0.0)
    }

    pub fn expand(self, pad: f32) -> Self {
        Self {
            min_x: self.min_x - pad,
            min_y: self.min_y - pad,
            max_x: self.max_x + pad,
            max_y: self.max_y + pad,
        }
    }

    pub fn intersects_point(self, x: f32, y: f32, pad: f32) -> bool {
        x >= self.min_x - pad
            && x <= self.max_x + pad
            && y >= self.min_y - pad
            && y <= self.max_y + pad
    }
}

/// A single continuous freehand graphite pencil stroke on the page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub id: u64,
    pub points: Vec<StrokePoint>,
    /// Base nib width (in page pixels) recorded when the stroke was drawn.
    pub base_width: f32,
    /// Whether this stroke was created during an active Pencil Trial bookmark.
    pub is_trial: bool,
    pub bounds: Bounds,
}

impl Stroke {
    pub fn new(id: u64, start: StrokePoint, base_width: f32, is_trial: bool) -> Self {
        Self {
            id,
            points: vec![start],
            base_width,
            is_trial,
            bounds: Bounds::from_point(start),
        }
    }

    pub fn push(&mut self, pt: StrokePoint) -> bool {
        self.push_with_min_dist(pt, 0.008)
    }

    pub fn push_with_min_dist(&mut self, pt: StrokePoint, min_dist: f32) -> bool {
        if let Some(&last) = self.points.last() {
            if last.dist(pt) < min_dist {
                return false;
            }
        }
        self.bounds.include(pt);
        self.points.push(pt);
        true
    }

    pub fn recompute_bounds(&mut self) {
        if let Some(&first) = self.points.first() {
            let mut b = Bounds::from_point(first);
            for &p in &self.points[1..] {
                b.include(p);
            }
            self.bounds = b;
        }
    }

    pub fn total_length(&self) -> f32 {
        self.points
            .windows(2)
            .map(|w| w[0].dist(w[1]))
            .sum()
    }

    /// Returns true if any segment of this grid-space stroke passes within `radius_grid`
    /// of `(gx, gy)`, accounting for the stroke's physical `base_width` in grid units.
    pub fn hits_circle_grid(&self, gx: f32, gy: f32, radius_grid: f32, cell_size: f32) -> bool {
        let half_w = (self.base_width * 0.5) / cell_size.max(1.0);
        self.hits_circle_raw(gx, gy, radius_grid + half_w)
    }

    fn hits_circle_raw(&self, x: f32, y: f32, r: f32) -> bool {
        if !self.bounds.intersects_point(x, y, r) {
            return false;
        }
        let r2 = r * r;
        if self.points.len() == 1 {
            let dx = self.points[0].x - x;
            let dy = self.points[0].y - y;
            return dx * dx + dy * dy <= r2;
        }
        for seg in self.points.windows(2) {
            if point_to_segment_dist_sq(x, y, seg[0].x, seg[0].y, seg[1].x, seg[1].y) <= r2 {
                return true;
            }
        }
        false
    }
}

pub fn point_to_segment_dist_sq(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let abx = bx - ax;
    let aby = by - ay;
    let ab_len_sq = abx * abx + aby * aby;
    if ab_len_sq < 1e-6 {
        let dx = px - ax;
        let dy = py - ay;
        return dx * dx + dy * dy;
    }
    let t = (((px - ax) * abx + (py - ay) * aby) / ab_len_sq).clamp(0.0, 1.0);
    let cx = ax + t * abx;
    let cy = ay + t * aby;
    let dx = px - cx;
    let dy = py - cy;
    dx * dx + dy * dy
}

/// Checks if two line segments (p1-p2) and (q1-q2) intersect and returns the intersection point.
pub fn segments_intersect(
    p1: (f32, f32),
    p2: (f32, f32),
    q1: (f32, f32),
    q2: (f32, f32),
) -> Option<(f32, f32)> {
    let r = (p2.0 - p1.0, p2.1 - p1.1);
    let s = (q2.0 - q1.0, q2.1 - q1.1);
    let denom = r.0 * s.1 - r.1 * s.0;
    if denom.abs() < 1e-5 {
        return None;
    }
    let qp = (q1.0 - p1.0, q1.1 - p1.1);
    let t = (qp.0 * s.1 - qp.1 * s.0) / denom;
    let u = (qp.0 * r.1 - qp.1 * r.0) / denom;
    if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
        Some((p1.0 + t * r.0, p1.1 + t * r.1))
    } else {
        None
    }
}
