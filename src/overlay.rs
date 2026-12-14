use crate::collage::{Action, Collage, Tile};
use crate::command_bar::{CommandBar, OUTLINE_PADDING};
use crate::mask::{Drag, intersect};
use crate::raster::{Surface, height, width};
use std::ptr::null_mut;
use std::time::Instant;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::*;

pub struct Selection {
    pub bounds: RECT,
    pub original: Surface,
    frame: Surface,
    pub drag: Option<Drag>,
    pub collage: Option<Collage>,
    pub started: Instant,
    pub painted: bool,
    pub bar: CommandBar,
}

impl Selection {
    pub fn new(bounds: RECT, bar: CommandBar, started: Instant) -> Result<Self, &'static str> {
        let original = Surface::capture(bounds)?;
        let frame = original.blank_like()?;
        Ok(Self {
            bounds,
            original,
            frame,
            bar,
            drag: None,
            collage: None,
            started,
            painted: false,
        })
    }

    pub fn client_bounds(&self) -> RECT {
        RECT {
            left: 0,
            top: 0,
            right: width(self.bounds),
            bottom: height(self.bounds),
        }
    }

    pub fn edit_action(&self) -> Option<Action> {
        self.collage.as_ref().and_then(Collage::editing)
    }

    pub fn is_adjusting(&self) -> bool {
        self.drag.is_some() || self.edit_action().is_some()
    }

    pub fn paint(&mut self, dc: HDC, dirty: RECT) {
        let dirty = intersect(dirty, self.client_bounds());
        if width(dirty) <= 0 || height(dirty) <= 0 {
            return;
        }
        let shapes: Vec<_> = self
            .collage
            .iter()
            .flat_map(Collage::tiles)
            .map(Tile::shape)
            .chain(self.drag.iter().map(Drag::shape))
            .filter(|shape| {
                let affected = intersect(padded(shape.bounds(), OUTLINE_PADDING), dirty);
                width(affected) > 0 && height(affected) > 0
            })
            .collect();
        self.original.compose(&mut self.frame, dirty, &shapes);
        let buffer = self.frame.dc;

        unsafe {
            IntersectClipRect(buffer, dirty.left, dirty.top, dirty.right, dirty.bottom);
            for shape in shapes {
                self.bar.paint_outline(buffer, shape);
            }
            if self.drag.is_none() {
                if let Some(bounds) = self.collage.as_ref().and_then(Collage::selected_bounds) {
                    let handle_area =
                        intersect(padded(bounds, self.bar.handle_hit_radius()), dirty);
                    if width(handle_area) > 0 && height(handle_area) > 0 {
                        self.bar.paint_handles(buffer, bounds);
                    }
                }
                if self.edit_action().is_none() {
                    self.bar.paint(
                        buffer,
                        dirty,
                        self.collage.as_ref().map(|c| c.tiles().len()),
                    );
                }
            }
            SelectClipRgn(buffer, null_mut());

            // The window always receives a complete frame, including the selection outline.
            BitBlt(
                dc,
                dirty.left,
                dirty.top,
                width(dirty),
                height(dirty),
                buffer,
                dirty.left,
                dirty.top,
                SRCCOPY,
            );
        }
    }
}

pub fn padded(rect: RECT, amount: i32) -> RECT {
    RECT {
        left: rect.left - amount,
        top: rect.top - amount,
        right: rect.right + amount,
        bottom: rect.bottom + amount,
    }
}
