//! Widget geometry: grid snapping, neighbour alignment and on-screen clamping.
//!
//! Everything here is pure and works in *layout units*: 1/96 inch, relative to
//! the top-left of a monitor's work area. DPI is applied only at the edge, in
//! [`Rect::to_physical`]. Interface scale never changes a widget's layout size.

pub const GRID: f32 = 8.0;
/// Gap offered when a widget is snapped beside another.
pub const GAP: f32 = 8.0;
/// Distance at which a neighbour's edge wins over the grid.
const ATTRACT: f32 = 10.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PhysicalRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl PhysicalRect {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
    pub fn contains_rect(&self, o: &PhysicalRect) -> bool {
        self.left <= o.left && self.top <= o.top && self.right >= o.right && self.bottom >= o.bottom
    }
    fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }
}

/// Which edges a drag is changing. All four means a move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edges {
    pub left: bool,
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
}

impl Edges {
    pub const MOVE: Edges = Edges { left: true, top: true, right: true, bottom: true };
}

impl Rect {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    /// Rounds edges rather than sizes, so widgets sharing an edge in layout
    /// units share the same pixel at any DPI.
    pub fn to_physical(self, origin: (i32, i32), scale: f32) -> PhysicalRect {
        let px = |v: f32| (v * scale).round() as i32;
        PhysicalRect {
            left: origin.0 + px(self.x),
            top: origin.1 + px(self.y),
            right: origin.0 + px(self.right()),
            bottom: origin.1 + px(self.bottom()),
        }
    }

    pub fn from_physical(r: PhysicalRect, origin: (i32, i32), scale: f32) -> Rect {
        Rect {
            x: (r.left - origin.0) as f32 / scale,
            y: (r.top - origin.1) as f32 / scale,
            w: r.width() as f32 / scale,
            h: r.height() as f32 / scale,
        }
    }

    /// Fits the widget inside `area` (width, height), honouring `min` size.
    pub fn clamped(self, area: (f32, f32), min: (f32, f32)) -> Rect {
        let w = self.w.max(min.0).min(area.0.max(min.0));
        let h = self.h.max(min.1).min(area.1.max(min.1));
        Rect { x: self.x.min(area.0 - w).max(0.0), y: self.y.min(area.1 - h).max(0.0), w, h }
    }
}

fn to_grid(v: f32) -> f32 {
    (v / GRID).round() * GRID
}

/// Minimum size after interface scaling, rounded up to the grid.
pub fn scaled_min(min: (f32, f32), interface_scale: f32) -> (f32, f32) {
    let up = |v: f32| (v * interface_scale / GRID).ceil() * GRID;
    (up(min.0), up(min.1))
}

/// Nearest attracting line to `edge`, if one is close enough.
fn attract(edge: f32, lines: &[f32]) -> Option<f32> {
    lines
        .iter()
        .copied()
        .filter(|l| (l - edge).abs() <= ATTRACT)
        .min_by(|a, b| (a - edge).abs().total_cmp(&(b - edge).abs()))
}

/// Alignment lines along one axis, for the leading and trailing edges.
fn lines(neighbours: &[(f32, f32)], extent: f32) -> (Vec<f32>, Vec<f32>) {
    let mut lead = vec![0.0];
    let mut trail = vec![extent];
    for &(a, b) in neighbours {
        lead.extend([a, b + GAP]);
        trail.extend([b, a - GAP]);
    }
    (lead, trail)
}

fn snap_axis(pos: f32, len: f32, min: f32, extent: f32, moving: (bool, bool), near: &[(f32, f32)]) -> (f32, f32) {
    let (lead, trail) = lines(near, extent);
    let end = pos + len;
    match moving {
        (true, true) => {
            let a = attract(pos, &lead).map(|l| l - pos);
            let b = attract(end, &trail).map(|l| l - end);
            let shift = match (a, b) {
                (Some(a), Some(b)) => Some(if a.abs() <= b.abs() { a } else { b }),
                (a, b) => a.or(b),
            };
            let p = shift.map_or_else(|| to_grid(pos), |s| pos + s);
            (p.min(extent - len).max(0.0), len)
        }
        (true, false) => {
            let p = attract(pos, &lead).unwrap_or_else(|| to_grid(pos)).max(0.0).min(end - min);
            (p, end - p)
        }
        (false, true) => {
            let e = attract(end, &trail).unwrap_or_else(|| to_grid(end)).min(extent).max(pos + min);
            (pos, e - pos)
        }
        (false, false) => (pos, len),
    }
}

/// Snaps a dragged rectangle to neighbours, work-area edges or the grid.
pub fn snap(r: Rect, edges: Edges, area: (f32, f32), min: (f32, f32), neighbours: &[Rect]) -> Rect {
    let xs: Vec<_> = neighbours.iter().map(|n| (n.x, n.right())).collect();
    let ys: Vec<_> = neighbours.iter().map(|n| (n.y, n.bottom())).collect();
    let (x, w) = snap_axis(r.x, r.w, min.0, area.0, (edges.left, edges.right), &xs);
    let (y, h) = snap_axis(r.y, r.h, min.1, area.1, (edges.top, edges.bottom), &ys);
    Rect { x, y, w, h }
}

/// True if `covers` together hide every pixel of `target`.
pub fn fully_covered(target: PhysicalRect, covers: impl IntoIterator<Item = PhysicalRect>) -> bool {
    let mut open = vec![target];
    for c in covers {
        let mut next = Vec::with_capacity(open.len());
        for o in open {
            let hit = PhysicalRect {
                left: o.left.max(c.left),
                top: o.top.max(c.top),
                right: o.right.min(c.right),
                bottom: o.bottom.min(c.bottom),
            };
            if hit.is_empty() {
                next.push(o);
                continue;
            }
            next.extend(
                [
                    PhysicalRect { bottom: hit.top, ..o },
                    PhysicalRect { top: hit.bottom, ..o },
                    PhysicalRect { top: hit.top, bottom: hit.bottom, right: hit.left, ..o },
                    PhysicalRect { top: hit.top, bottom: hit.bottom, left: hit.right, ..o },
                ]
                .into_iter()
                .filter(|r| !r.is_empty()),
            );
        }
        if next.is_empty() {
            return true;
        }
        open = next;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: (f32, f32) = (1920.0, 1032.0);
    const MIN: (f32, f32) = (136.0, 40.0);
    fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    fn p(left: i32, top: i32, right: i32, bottom: i32) -> PhysicalRect {
        PhysicalRect { left, top, right, bottom }
    }

    #[test]
    fn moves_snap_to_grid() {
        assert_eq!(snap(r(101.0, 202.0, 200.0, 100.0), Edges::MOVE, AREA, MIN, &[]), r(104.0, 200.0, 200.0, 100.0));
    }

    #[test]
    fn neighbour_edge_beats_grid_and_keeps_size() {
        let n = r(300.0, 303.0, 200.0, 101.0); // deliberately off-grid
        let s = snap(r(306.0, 409.0, 200.0, 100.0), Edges::MOVE, AREA, MIN, &[n]);
        assert_eq!(s, r(300.0, 412.0, 200.0, 100.0)); // left-aligned, one gap below
    }

    #[test]
    fn resize_respects_minimum_and_fixed_edge() {
        let e = Edges { left: true, top: false, right: false, bottom: false };
        let s = snap(r(390.0, 100.0, 10.0, 100.0), e, AREA, MIN, &[]);
        assert_eq!((s.right(), s.w), (400.0, 136.0));
    }

    #[test]
    fn offscreen_rect_is_recovered() {
        assert_eq!(r(5000.0, -900.0, 200.0, 100.0).clamped(AREA, MIN), r(1720.0, 0.0, 200.0, 100.0));
        assert_eq!(r(0.0, 0.0, 9000.0, 1.0).clamped(AREA, MIN), r(0.0, 0.0, 1920.0, 40.0));
    }

    #[test]
    fn adjacent_widgets_share_pixels_at_fractional_dpi() {
        let a = r(8.0, 8.0, 101.0, 50.0).to_physical((0, 0), 1.25);
        let b = r(109.0, 8.0, 77.0, 50.0).to_physical((0, 0), 1.25);
        assert_eq!(a.right, b.left);
    }

    #[test]
    fn coverage_combines_windows() {
        let t = p(0, 0, 100, 100);
        assert!(fully_covered(t, [p(-5, -5, 60, 200), p(50, 0, 100, 100)]));
        assert!(!fully_covered(t, [p(0, 0, 60, 100), p(61, 0, 100, 100)]));
        assert!(!fully_covered(t, []));
    }
}
