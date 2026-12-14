use crate::raster::{height, width};
use windows_sys::Win32::Foundation::RECT;

const GUTTER: u32 = 4;
const TOO_LARGE: &str = "The collage is too large to copy.";

pub struct Tile {
    pub region: RECT,
    pub x: u32,
    pub y: u32,
}

pub struct Layout {
    pub width: u32,
    pub height: u32,
    pub tiles: Vec<Tile>,
}

impl Layout {
    pub fn pack(regions: impl ExactSizeIterator<Item = RECT>) -> Result<Self, &'static str> {
        let count = regions.len();
        if count == 0 {
            return Err("Add a capture to the collage first.");
        }
        let root = count.isqrt();
        let columns = root + usize::from(root * root < count);
        let mut layout = Self {
            width: 0,
            height: 0,
            tiles: Vec::new(),
        };
        layout
            .tiles
            .try_reserve_exact(count)
            .map_err(|_| TOO_LARGE)?;
        let (mut x, mut y, mut row_height) = (0u32, 0u32, 0u32);
        for (index, region) in regions.enumerate() {
            if index != 0 && index % columns == 0 {
                y = layout.height.checked_add(GUTTER).ok_or(TOO_LARGE)?;
                x = 0;
                row_height = 0;
            } else if index != 0 {
                x = x.checked_add(GUTTER).ok_or(TOO_LARGE)?;
            }
            let tile_width = u32::try_from(width(region)).map_err(|_| TOO_LARGE)?;
            let tile_height = u32::try_from(height(region)).map_err(|_| TOO_LARGE)?;
            layout.tiles.push(Tile { region, x, y });
            x = x.checked_add(tile_width).ok_or(TOO_LARGE)?;
            row_height = row_height.max(tile_height);
            layout.width = layout.width.max(x);
            layout.height = y.checked_add(row_height).ok_or(TOO_LARGE)?;
        }
        Ok(layout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(w: i32, h: i32) -> RECT {
        RECT {
            left: 10,
            top: 20,
            right: 10 + w,
            bottom: 20 + h,
        }
    }

    #[test]
    fn packs_in_capture_order_and_wraps_after_the_tallest_tile() {
        let layout =
            Layout::pack([region(50, 40), region(20, 70), region(30, 25)].into_iter()).unwrap();
        assert_eq!((layout.width, layout.height), (74, 99));
        let positions: Vec<_> = layout.tiles.iter().map(|tile| (tile.x, tile.y)).collect();
        assert_eq!(positions, [(0, 0), (54, 0), (0, 74)]);
        assert_eq!(layout.tiles[1].region.left, 10);
    }

    #[test]
    fn a_single_tile_keeps_its_dimensions() {
        let layout = Layout::pack([region(239, 101)].into_iter()).unwrap();
        assert_eq!((layout.width, layout.height), (239, 101));
    }
}
