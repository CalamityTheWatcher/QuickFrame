use crate::mask::intersect;
use crate::raster::{RgbaImage, height, width};
use std::rc::Rc;
use tiny_skia::{
    BlendMode, FillRule, FilterQuality, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint,
    Rect, Stroke, Transform,
};
use windows_sys::Win32::Foundation::{POINT, RECT};

pub type Ink = [u8; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Rectangle,
    Oval,
    Line,
    Arrow,
    Triangle,
    Diamond,
    RoundedRectangle,
}

impl Shape {
    pub const ALL: [Self; 7] = [
        Self::Rectangle,
        Self::Oval,
        Self::Line,
        Self::Arrow,
        Self::Triangle,
        Self::Diamond,
        Self::RoundedRectangle,
    ];
}

#[derive(Clone)]
pub struct Layer {
    pub bounds: RECT,
    pixels: Rc<Pixmap>,
}

impl PartialEq for Layer {
    fn eq(&self, other: &Self) -> bool {
        let a = self.bounds;
        let b = other.bounds;
        a.left == b.left
            && a.top == b.top
            && a.right == b.right
            && a.bottom == b.bottom
            && (Rc::ptr_eq(&self.pixels, &other.pixels) || self.pixels == other.pixels)
    }
}

impl Layer {
    pub fn from_draft(draft: Draft, canvas: RECT) -> Option<Self> {
        let bounds = intersect(draft.bounds(), canvas);
        let mut pixels = Pixmap::new(
            width(bounds).try_into().ok()?,
            height(bounds).try_into().ok()?,
        )?;
        draft.paint(
            &mut pixels,
            Transform::from_translate(-bounds.left as f32, -bounds.top as f32),
        );
        Some(Self {
            bounds,
            pixels: Rc::new(pixels),
        })
    }

    pub fn from_text(at: POINT, w: u32, h: u32, alpha: Vec<u8>, color: Ink) -> Option<Self> {
        let mut pixels = Pixmap::new(w, h)?;
        for (pixel, a) in pixels
            .data_mut()
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(alpha)
        {
            *pixel = [
                premultiply(color[0], a),
                premultiply(color[1], a),
                premultiply(color[2], a),
                a,
            ];
        }
        let layer = Self {
            bounds: RECT {
                left: at.x,
                top: at.y,
                right: at.x + w as i32,
                bottom: at.y + h as i32,
            },
            pixels: Rc::new(pixels),
        };
        (!layer.empty()).then_some(layer)
    }

    pub fn paint(&self, target: &mut Pixmap, sx: f32, sy: f32) {
        let transform = Transform::from_row(
            sx * width(self.bounds) as f32 / self.pixels.width() as f32,
            0.0,
            0.0,
            sy * height(self.bounds) as f32 / self.pixels.height() as f32,
            sx * self.bounds.left as f32,
            sy * self.bounds.top as f32,
        );
        let paint = PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..Default::default()
        };
        target.draw_pixmap(0, 0, self.bitmap().as_ref(), &paint, transform, None);
    }

    pub fn bitmap(&self) -> &Pixmap {
        &self.pixels
    }

    pub fn erase(&mut self, from: POINT, to: POINT, size: i32) {
        let pad = (size + 1) / 2 + 2;
        if self.bounds.left >= from.x.max(to.x) + pad
            || self.bounds.right <= from.x.min(to.x) - pad
            || self.bounds.top >= from.y.max(to.y) + pad
            || self.bounds.bottom <= from.y.min(to.y) - pad
        {
            return;
        }
        let sx = self.pixels.width() as f32 / width(self.bounds) as f32;
        let sy = self.pixels.height() as f32 / height(self.bounds) as f32;
        let tf = Transform::from_row(
            sx,
            0.0,
            0.0,
            sy,
            -sx * self.bounds.left as f32,
            -sy * self.bounds.top as f32,
        );
        let paint = Paint {
            blend_mode: BlendMode::Clear,
            anti_alias: true,
            ..Default::default()
        };
        stroke_points(
            Rc::make_mut(&mut self.pixels),
            &[from, to],
            size,
            &paint,
            tf,
        );
    }

    pub fn empty(&self) -> bool {
        self.pixels
            .data()
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[3] == 0)
    }
}

pub struct Draft {
    points: Vec<POINT>,
    shape: Option<Shape>,
    size: i32,
    color: Ink,
}

impl Draft {
    pub fn new(point: POINT, shape: Option<Shape>, size: i32, color: Ink) -> Self {
        Self {
            points: vec![point],
            shape,
            size,
            color,
        }
    }

    pub fn update(&mut self, point: POINT) {
        let last = self.points.last().unwrap();
        if (point.x, point.y) != (last.x, last.y) {
            if self.shape.is_some() && self.points.len() == 2 {
                self.points[1] = point;
            } else {
                self.points.push(point);
            }
        }
    }

    pub fn valid(&self) -> bool {
        self.shape.is_none() || self.points.len() > 1
    }

    fn bounds(&self) -> RECT {
        let first = self.points[0];
        let rect = self.points.iter().fold(
            RECT {
                left: first.x,
                top: first.y,
                right: first.x,
                bottom: first.y,
            },
            |r, p| RECT {
                left: r.left.min(p.x),
                top: r.top.min(p.y),
                right: r.right.max(p.x),
                bottom: r.bottom.max(p.y),
            },
        );
        let pad = if self.shape == Some(Shape::Arrow) {
            self.size * 4 + 12
        } else {
            (self.size + 1) / 2 + 2
        };
        RECT {
            left: rect.left - pad,
            top: rect.top - pad,
            right: rect.right + pad + 1,
            bottom: rect.bottom + pad + 1,
        }
    }

    pub fn paint(&self, target: &mut Pixmap, transform: Transform) {
        let [r, g, b] = self.color;
        let mut paint = Paint {
            anti_alias: true,
            ..Default::default()
        };
        paint.set_color_rgba8(r, g, b, 255);
        if let Some(shape) = self.shape {
            if let Some(path) = shape_path(
                shape,
                self.points[0],
                *self.points.last().unwrap(),
                self.size,
            ) {
                target.stroke_path(&path, &paint, &stroke(self.size), transform, None);
            }
        } else {
            stroke_points(target, &self.points, self.size, &paint, transform);
        }
    }
}

fn stroke(size: i32) -> Stroke {
    Stroke {
        width: size as f32,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    }
}

fn stroke_points(
    target: &mut Pixmap,
    points: &[POINT],
    size: i32,
    paint: &Paint<'_>,
    tf: Transform,
) {
    let first = points[0];
    if points.iter().all(|p| (p.x, p.y) == (first.x, first.y)) {
        if let Some(path) =
            PathBuilder::from_circle(first.x as f32, first.y as f32, size as f32 / 2.0)
        {
            target.fill_path(&path, paint, FillRule::Winding, tf, None);
        }
        return;
    }
    let mut builder = PathBuilder::new();
    builder.move_to(first.x as f32, first.y as f32);
    for point in &points[1..] {
        builder.line_to(point.x as f32, point.y as f32);
    }
    if let Some(path) = builder.finish() {
        target.stroke_path(&path, paint, &stroke(size), tf, None);
    }
}

fn shape_path(kind: Shape, start: POINT, end: POINT, size: i32) -> Option<tiny_skia::Path> {
    let (ax, ay, bx, by) = (start.x as f32, start.y as f32, end.x as f32, end.y as f32);
    let (l, t, r, b) = (ax.min(bx), ay.min(by), ax.max(bx), ay.max(by));
    let (cx, cy) = ((l + r) / 2.0, (t + b) / 2.0);
    let mut p = PathBuilder::new();
    match kind {
        Shape::Line | Shape::Arrow => {
            p.move_to(ax, ay);
            p.line_to(bx, by);
            let distance = (bx - ax).hypot(by - ay);
            if kind == Shape::Arrow && distance > 0.0 {
                let (ux, uy) = ((bx - ax) / distance, (by - ay) / distance);
                let head = (size as f32 * 3.0 + 7.0).min(distance * 0.75);
                let (hx, hy) = (bx - ux * head, by - uy * head);
                p.move_to(hx - uy * head * 0.55, hy + ux * head * 0.55);
                p.line_to(bx, by);
                p.line_to(hx + uy * head * 0.55, hy - ux * head * 0.55);
            }
        }
        Shape::Rectangle => p.push_rect(Rect::from_ltrb(l, t, r, b)?),
        Shape::Oval => p.push_oval(Rect::from_ltrb(l, t, r, b)?),
        Shape::Triangle => {
            p.move_to(cx, t);
            p.line_to(r, b);
            p.line_to(l, b);
            p.close();
        }
        Shape::Diamond => {
            p.move_to(cx, t);
            p.line_to(r, cy);
            p.line_to(cx, b);
            p.line_to(l, cy);
            p.close();
        }
        Shape::RoundedRectangle => {
            let z = ((r - l).min(b - t) * 0.23).min(24.0);
            p.move_to(l + z, t);
            p.line_to(r - z, t);
            p.quad_to(r, t, r, t + z);
            p.line_to(r, b - z);
            p.quad_to(r, b, r - z, b);
            p.line_to(l + z, b);
            p.quad_to(l, b, l, b - z);
            p.line_to(l, t + z);
            p.quad_to(l, t, l + z, t);
            p.close();
        }
    }
    p.finish()
}

pub fn photo(image: &RgbaImage, w: u32, h: u32, checker: bool) -> Option<Pixmap> {
    let mut out = Pixmap::new(w, h)?;
    let source = image.pixels.as_chunks::<4>().0;
    for (i, dst) in out.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i % w as usize, i / w as usize);
        let from_x = x * image.width as usize / w as usize;
        let from_y = y * image.height as usize / h as usize;
        let [r, g, b, a] = source[from_y * image.width as usize + from_x];
        let backdrop = if checker {
            premultiply(if (x / 12 + y / 12) % 2 == 0 { 55 } else { 42 }, 255 - a)
        } else {
            0
        };
        *dst = [
            premultiply(r, a) + backdrop,
            premultiply(g, a) + backdrop,
            premultiply(b, a) + backdrop,
            if checker { 255 } else { a },
        ];
    }
    Some(out)
}

fn premultiply(c: u8, a: u8) -> u8 {
    ((u16::from(c) * u16::from(a) + 127) / 255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    fn point(x: i32, y: i32) -> POINT {
        POINT { x, y }
    }

    #[test]
    fn eraser_and_transform_apply_to_the_annotation_layer() {
        let limit = RECT {
            left: 0,
            top: 0,
            right: 100,
            bottom: 80,
        };
        let mut draft = Draft::new(point(10, 15), None, 9, [230, 40, 40]);
        draft.update(point(75, 15));
        let mut layer = Layer::from_draft(draft, limit).unwrap();
        layer.erase(point(35, 15), point(40, 15), 12);
        layer.bounds.top += 25;
        layer.bounds.bottom += 25;
        let mut preview = Pixmap::new(100, 80).unwrap();
        layer.paint(&mut preview, 1.0, 1.0);
        assert_eq!(preview.pixel(37, 40).unwrap().alpha(), 0);
        assert_eq!(preview.pixel(23, 40).unwrap().alpha(), 255);
        assert_eq!(preview.pixel(23, 15).unwrap().alpha(), 0);
    }
}
