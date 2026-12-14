use std::iter::Peekable;
use std::ops::Range;
use windows_sys::Win32::Foundation::{POINT, RECT};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum Mode {
    #[default]
    Rectangle = 0,
    Circle = 1,
    Freeform = 2,
}

impl Mode {
    pub const ALL: [Self; 3] = [Self::Rectangle, Self::Circle, Self::Freeform];
}

pub struct Drag {
    mode: Mode,
    anchor: POINT,
    tip: POINT,
    trace: Vec<POINT>,
    trace_bounds: RECT,
}

impl Drag {
    pub fn new(mode: Mode, point: POINT) -> Self {
        Self {
            mode,
            anchor: point,
            tip: point,
            trace: if mode == Mode::Freeform {
                vec![point]
            } else {
                Vec::new()
            },
            trace_bounds: between(point, point),
        }
    }

    pub fn update(&mut self, point: POINT) -> bool {
        if self.tip.x == point.x && self.tip.y == point.y {
            return false;
        }
        self.tip = point;
        if self.mode == Mode::Freeform {
            self.trace.push(point);
            self.trace_bounds.left = self.trace_bounds.left.min(point.x);
            self.trace_bounds.top = self.trace_bounds.top.min(point.y);
            self.trace_bounds.right = self.trace_bounds.right.max(point.x);
            self.trace_bounds.bottom = self.trace_bounds.bottom.max(point.y);
        }
        true
    }

    pub fn shape(&self) -> Shape<'_> {
        match self.mode {
            Mode::Rectangle => Shape::Rectangle(between(self.anchor, self.tip)),
            Mode::Circle => Shape::Ellipse(between(self.anchor, self.tip)),
            Mode::Freeform => Shape::Freeform {
                points: &self.trace,
                bounds: self.trace_bounds,
            },
        }
    }
}

#[derive(Clone, Copy)]
pub enum Shape<'a> {
    Rectangle(RECT),
    Ellipse(RECT),
    Freeform { points: &'a [POINT], bounds: RECT },
}

impl<'a> Shape<'a> {
    pub fn bounds(self) -> RECT {
        match self {
            Self::Rectangle(bounds) | Self::Ellipse(bounds) | Self::Freeform { bounds, .. } => {
                bounds
            }
        }
    }

    pub fn scan(self, clip: RECT) -> Scanlines<'a> {
        let bounds = intersect(self.bounds(), clip);
        let mut edges = Vec::new();
        if let Self::Freeform { points, .. } = self
            && points.len() >= 3
        {
            edges.extend(
                points
                    .iter()
                    .copied()
                    .zip(points.iter().copied().cycle().skip(1))
                    .filter_map(|(a, b)| Edge::new(a, b, bounds)),
            );
            edges.sort_unstable_by_key(|edge| edge.start);
        }
        Scanlines {
            shape: self,
            bounds,
            edges: edges.into_iter().peekable(),
            active: Vec::new(),
            crossings: Vec::new(),
            spans: Vec::new(),
        }
    }

    pub fn has_pixels(self, clip: RECT) -> bool {
        let bounds = intersect(self.bounds(), clip);
        let mut scanner = self.scan(clip);
        (bounds.top..bounds.bottom).any(|y| !scanner.spans(y).is_empty())
    }
}

pub struct Scanlines<'a> {
    shape: Shape<'a>,
    bounds: RECT,
    edges: Peekable<std::vec::IntoIter<Edge>>,
    active: Vec<Edge>,
    crossings: Vec<f64>,
    spans: Vec<Range<i32>>,
}

impl Scanlines<'_> {
    // Rows are consumed in increasing Y order. Spans are half-open pixel intervals.
    pub fn spans(&mut self, y: i32) -> &[Range<i32>] {
        self.spans.clear();
        let clip = self.bounds;
        if y < clip.top || y >= clip.bottom || clip.left >= clip.right {
            return &self.spans;
        }
        match self.shape {
            Shape::Rectangle(_) => self.spans.push(clip.left..clip.right),
            Shape::Ellipse(bounds) => {
                let radius_x = f64::from(bounds.right - bounds.left) / 2.0;
                let radius_y = f64::from(bounds.bottom - bounds.top) / 2.0;
                let from_top = f64::from(y - bounds.top) + 0.5;
                let delta_y = from_top / radius_y - 1.0;
                let extent = radius_x * (1.0 - delta_y * delta_y).sqrt();
                let center = f64::from(bounds.left) + radius_x;
                self.push_span(center - extent, center + extent);
            }
            Shape::Freeform { .. } => {
                while let Some(edge) = self.edges.next_if(|edge| edge.start <= y) {
                    self.active.push(edge);
                }
                self.active.retain(|edge| y < edge.end);
                self.crossings.clear();
                self.crossings
                    .extend(self.active.iter().map(|edge| edge.x_at(y)));
                self.crossings.sort_unstable_by(f64::total_cmp);
                for i in (0..self.crossings.len().saturating_sub(1)).step_by(2) {
                    self.push_span(self.crossings[i], self.crossings[i + 1]);
                }
            }
        }
        &self.spans
    }

    fn push_span(&mut self, left: f64, right: f64) {
        // Test pixel centers so preview and exported alpha land on the same pixels.
        let left = ((left - 0.5).ceil() as i32).max(self.bounds.left);
        let right = ((right - 0.5).ceil() as i32).min(self.bounds.right);
        if left < right {
            self.spans.push(left..right);
        }
    }
}

struct Edge {
    start: i32,
    end: i32,
    upper: POINT,
    dx_per_y: f64,
}

impl Edge {
    fn new(a: POINT, b: POINT, clip: RECT) -> Option<Self> {
        let (upper, lower) = if a.y < b.y { (a, b) } else { (b, a) };
        let start = upper.y.max(clip.top);
        let end = lower.y.min(clip.bottom);
        (start < end).then(|| Self {
            start,
            end,
            upper,
            dx_per_y: f64::from(lower.x - upper.x) / f64::from(lower.y - upper.y),
        })
    }

    fn x_at(&self, y: i32) -> f64 {
        f64::from(self.upper.x) + (f64::from(y - self.upper.y) + 0.5) * self.dx_per_y
    }
}

fn between(a: POINT, b: POINT) -> RECT {
    RECT {
        left: a.x.min(b.x),
        top: a.y.min(b.y),
        right: a.x.max(b.x),
        bottom: a.y.max(b.y),
    }
}

pub fn intersect(a: RECT, b: RECT) -> RECT {
    RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(x: i32, y: i32) -> POINT {
        POINT { x, y }
    }

    #[test]
    fn circle_stretches_between_opposite_corners_and_is_clipped() {
        let mut drag = Drag::new(Mode::Circle, point(7, 5));
        drag.update(point(-1, 1));
        let shape = drag.shape();
        let clip = between(point(0, 0), point(8, 8));
        let mut scan = shape.scan(clip);
        assert_eq!(scan.spans(1).first(), Some(&(0..6)));
        assert_eq!(scan.spans(2).first(), Some(&(0..7)));
        assert!(scan.spans(5).is_empty());
    }

    #[test]
    fn freeform_fills_a_concave_trace_and_closes_the_last_edge() {
        let mut drag = Drag::new(Mode::Freeform, point(0, 0));
        for point in [
            point(8, 0),
            point(8, 6),
            point(5, 6),
            point(5, 3),
            point(3, 3),
            point(3, 6),
            point(0, 6),
        ] {
            drag.update(point);
        }
        let shape = drag.shape();
        let clip = between(point(0, 0), point(8, 8));
        let mut scan = shape.scan(clip);
        assert_eq!(scan.spans(2).first(), Some(&(0..8)));
        assert_eq!(scan.spans(4), &[0..3, 5..8]);
        assert!(scan.spans(6).is_empty());
    }

    #[test]
    fn a_retraced_line_has_no_pixels() {
        let mut drag = Drag::new(Mode::Freeform, point(1, 1));
        drag.update(point(3, 3));
        drag.update(point(2, 2));
        assert!(!drag.shape().has_pixels(between(point(0, 0), point(8, 8))));
    }
}
