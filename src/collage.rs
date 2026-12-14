use crate::mask::{Drag, Shape};
use crate::raster::{height, width};
use windows_sys::Win32::Foundation::{POINT, RECT};

#[derive(Default)]
pub struct Collage {
    tiles: Vec<Tile>,
    selected: Option<usize>,
    edit: Option<Edit>,
}

impl Collage {
    pub fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    pub fn add(&mut self, drag: Drag) {
        self.selected = Some(self.tiles.len());
        self.tiles.push(Tile {
            bounds: drag.shape().bounds(),
            original: drag,
            adjusted_trace: Vec::new(),
        });
    }

    pub fn selected_bounds(&self) -> Option<RECT> {
        self.selected.map(|index| self.tiles[index].bounds)
    }

    pub fn editing(&self) -> Option<Action> {
        self.edit.as_ref().map(|edit| edit.action)
    }

    fn hit(&self, point: POINT, radius: i32) -> Option<(usize, Action)> {
        if let Some(index) = self.selected
            && let Some(handle) = Handle::hit(self.tiles[index].bounds, point, radius)
        {
            return Some((index, Action::Resize(handle)));
        }
        self.tiles
            .iter()
            .enumerate()
            .rev()
            .find(|(_, tile)| tile.contains(point))
            .map(|(index, _)| (index, Action::Move))
    }

    pub fn hover(&self, point: POINT, radius: i32) -> Option<Action> {
        self.hit(point, radius).map(|(_, action)| action)
    }

    pub fn begin_edit(&mut self, point: POINT, radius: i32) -> Option<Action> {
        let (index, action) = self.hit(point, radius)?;
        self.selected = Some(index);
        self.edit = Some(Edit {
            action,
            point,
            bounds: self.tiles[index].bounds,
        });
        Some(action)
    }

    pub fn update_edit(&mut self, point: POINT, desktop: RECT) -> Option<(RECT, RECT)> {
        let edit = self.edit.as_ref()?;
        let tile = &mut self.tiles[self.selected.expect("an edit has a selected tile")];
        let old = tile.bounds;
        let bounds = edit.adjust(point, desktop);
        tile.set_bounds(bounds).then_some((old, bounds))
    }

    pub fn finish_edit(&mut self) {
        self.edit = None;
    }
}

pub struct Tile {
    original: Drag,
    bounds: RECT,
    adjusted_trace: Vec<POINT>,
}

impl Tile {
    pub fn shape(&self) -> Shape<'_> {
        match self.original.shape() {
            Shape::Rectangle(_) => Shape::Rectangle(self.bounds),
            Shape::Ellipse(_) => Shape::Ellipse(self.bounds),
            Shape::Freeform { points, .. } => Shape::Freeform {
                points: if self.adjusted_trace.is_empty() {
                    points
                } else {
                    &self.adjusted_trace
                },
                bounds: self.bounds,
            },
        }
    }

    fn contains(&self, point: POINT) -> bool {
        let bounds = self.bounds;
        if point.x < bounds.left
            || point.x >= bounds.right
            || point.y < bounds.top
            || point.y >= bounds.bottom
        {
            return false;
        }
        let shape = self.shape();
        matches!(shape, Shape::Rectangle(_))
            || shape.has_pixels(RECT {
                left: point.x,
                top: point.y,
                right: point.x + 1,
                bottom: point.y + 1,
            })
    }

    fn set_bounds(&mut self, bounds: RECT) -> bool {
        let old = self.bounds;
        if old.left == bounds.left
            && old.top == bounds.top
            && old.right == bounds.right
            && old.bottom == bounds.bottom
        {
            return false;
        }
        if let Shape::Freeform {
            points,
            bounds: original,
        } = self.original.shape()
        {
            // Project the original trace each time so repeated resizes do not round away detail.
            let adjusted: Vec<_> = points
                .iter()
                .map(|point| POINT {
                    x: bounds.left
                        + scale_offset(point.x - original.left, width(original), width(bounds)),
                    y: bounds.top
                        + scale_offset(point.y - original.top, height(original), height(bounds)),
                })
                .collect();
            let shape = Shape::Freeform {
                points: &adjusted,
                bounds,
            };
            if !shape.has_pixels(bounds) {
                return false;
            }
            self.adjusted_trace = adjusted;
        }
        self.bounds = bounds;
        true
    }
}

fn scale_offset(offset: i32, from: i32, to: i32) -> i32 {
    ((i64::from(offset) * i64::from(to) + i64::from(from) / 2) / i64::from(from)) as i32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Move,
    Resize(Handle),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

impl Handle {
    pub const ALL: [Self; 8] = [
        Self::TopLeft,
        Self::Top,
        Self::TopRight,
        Self::Right,
        Self::BottomRight,
        Self::Bottom,
        Self::BottomLeft,
        Self::Left,
    ];

    pub fn point(self, bounds: RECT) -> POINT {
        POINT {
            x: match self {
                Self::TopLeft | Self::BottomLeft | Self::Left => bounds.left,
                Self::TopRight | Self::BottomRight | Self::Right => bounds.right,
                Self::Top | Self::Bottom => bounds.left + width(bounds) / 2,
            },
            y: match self {
                Self::TopLeft | Self::TopRight | Self::Top => bounds.top,
                Self::BottomLeft | Self::BottomRight | Self::Bottom => bounds.bottom,
                Self::Left | Self::Right => bounds.top + height(bounds) / 2,
            },
        }
    }

    pub fn hit(bounds: RECT, point: POINT, radius: i32) -> Option<Self> {
        Self::ALL
            .into_iter()
            .filter_map(|handle| {
                let at = handle.point(bounds);
                let (dx, dy) = (point.x - at.x, point.y - at.y);
                (dx.abs() <= radius && dy.abs() <= radius).then(|| (dx * dx + dy * dy, handle))
            })
            .min_by_key(|(distance, _)| *distance)
            .map(|(_, handle)| handle)
    }
}

pub struct Edit {
    action: Action,
    point: POINT,
    bounds: RECT,
}

impl Edit {
    pub fn new(action: Action, point: POINT, bounds: RECT) -> Self {
        Self {
            action,
            point,
            bounds,
        }
    }

    pub fn adjust(&self, point: POINT, desktop: RECT) -> RECT {
        let (dx, dy) = (point.x - self.point.x, point.y - self.point.y);
        let mut bounds = self.bounds;
        match self.action {
            Action::Move => {
                let x = dx.clamp(desktop.left - bounds.left, desktop.right - bounds.right);
                let y = dy.clamp(desktop.top - bounds.top, desktop.bottom - bounds.bottom);
                bounds.left += x;
                bounds.right += x;
                bounds.top += y;
                bounds.bottom += y;
            }
            Action::Resize(handle) => {
                match handle {
                    Handle::TopLeft | Handle::BottomLeft | Handle::Left => {
                        bounds.left = (bounds.left + dx).clamp(desktop.left, bounds.right - 1)
                    }
                    Handle::TopRight | Handle::BottomRight | Handle::Right => {
                        bounds.right = (bounds.right + dx).clamp(bounds.left + 1, desktop.right)
                    }
                    Handle::Top | Handle::Bottom => {}
                }
                match handle {
                    Handle::TopLeft | Handle::TopRight | Handle::Top => {
                        bounds.top = (bounds.top + dy).clamp(desktop.top, bounds.bottom - 1)
                    }
                    Handle::BottomLeft | Handle::BottomRight | Handle::Bottom => {
                        bounds.bottom = (bounds.bottom + dy).clamp(bounds.top + 1, desktop.bottom)
                    }
                    Handle::Left | Handle::Right => {}
                }
            }
        }
        bounds
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mask::Mode;

    fn point(x: i32, y: i32) -> POINT {
        POINT { x, y }
    }
    fn area() -> RECT {
        RECT {
            left: 0,
            top: 0,
            right: 100,
            bottom: 75,
        }
    }
    fn add(collage: &mut Collage, mode: Mode, start: POINT, end: POINT) {
        let mut drag = Drag::new(mode, start);
        drag.update(end);
        collage.add(drag);
    }

    #[test]
    fn moving_a_tile_keeps_its_size_and_stops_at_the_desktop_edge() {
        let mut collage = Collage::default();
        add(&mut collage, Mode::Rectangle, point(5, 6), point(45, 36));
        assert_eq!(collage.begin_edit(point(20, 20), 5), Some(Action::Move));
        let (_, bounds) = collage.update_edit(point(99, 72), area()).unwrap();
        assert_eq!(
            (bounds.left, bounds.top, bounds.right, bounds.bottom),
            (60, 45, 100, 75)
        );
    }

    #[test]
    fn resizing_an_oval_holds_the_opposite_edge_and_keeps_it_an_oval() {
        let mut collage = Collage::default();
        add(&mut collage, Mode::Circle, point(15, 10), point(55, 30));
        assert_eq!(
            collage.begin_edit(point(55, 20), 5),
            Some(Action::Resize(Handle::Right))
        );
        let (_, bounds) = collage.update_edit(point(90, 48), area()).unwrap();
        assert_eq!(
            (bounds.left, bounds.top, bounds.right, bounds.bottom),
            (15, 10, 90, 30)
        );
        assert!(matches!(collage.tiles()[0].shape(), Shape::Ellipse(_)));
    }

    #[test]
    fn selecting_an_older_tile_does_not_reorder_the_collage() {
        let mut collage = Collage::default();
        add(&mut collage, Mode::Rectangle, point(5, 10), point(35, 35));
        add(&mut collage, Mode::Circle, point(54, 34), point(94, 65));
        assert_eq!(collage.begin_edit(point(20, 20), 5), Some(Action::Move));
        collage.update_edit(point(25, 20), area()).unwrap();
        collage.finish_edit();
        assert_eq!(collage.tiles()[0].shape().bounds().left, 10);
        assert_eq!(collage.tiles()[1].shape().bounds().left, 54);
    }
}
