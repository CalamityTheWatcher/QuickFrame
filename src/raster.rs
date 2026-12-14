use crate::collage::Tile;
use crate::mask::{Shape, intersect};
use crate::sheet::Layout;
use std::io::Write;
use std::mem::size_of;
use std::ptr::{NonNull, null_mut};
use windows_sys::Win32::Foundation::GlobalFree;
use windows_sys::Win32::Foundation::{HGLOBAL, HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::UI::ColorSystem::LCS_sRGB;
use windows_sys::core::w;

const CF_DIB: u32 = 8;
const CF_DIBV5: u32 = 17;

pub fn width(rect: RECT) -> i32 {
    rect.right - rect.left
}

pub fn height(rect: RECT) -> i32 {
    rect.bottom - rect.top
}

pub struct Surface {
    pub dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    pixels: NonNull<u32>,
    width: usize,
    height: usize,
}

impl Surface {
    fn new(source: HDC, width: i32, height: i32) -> Result<Self, &'static str> {
        if width <= 0 || height <= 0 {
            return Err("Windows reported an empty display area.");
        }
        // The DC, selected DIB and its pointer are owned together by this surface.
        unsafe {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..std::mem::zeroed()
                },
                ..std::mem::zeroed()
            };
            let dc = CreateCompatibleDC(source);
            if dc.is_null() {
                return Err("Could not open a graphics context.");
            }
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            let Some(pixels) = NonNull::new(bits.cast::<u32>()) else {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
                return Err("Could not allocate a desktop image.");
            };
            let previous = SelectObject(dc, bitmap);
            if previous.is_null() {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return Err("Could not select the desktop image.");
            }
            Ok(Self {
                dc,
                bitmap,
                previous,
                pixels,
                width: width as usize,
                height: height as usize,
            })
        }
    }

    pub fn capture(bounds: RECT) -> Result<Self, &'static str> {
        unsafe {
            let screen = GetDC(null_mut());
            if screen.is_null() {
                return Err("Could not access the Windows desktop.");
            }
            let result = Self::new(screen, width(bounds), height(bounds)).and_then(|surface| {
                if BitBlt(
                    surface.dc,
                    0,
                    0,
                    width(bounds),
                    height(bounds),
                    screen,
                    bounds.left,
                    bounds.top,
                    SRCCOPY | CAPTUREBLT | NOMIRRORBITMAP,
                ) == 0
                    || GdiFlush() == 0
                {
                    return Err("Windows could not capture this desktop.");
                }
                Ok(surface)
            });
            ReleaseDC(null_mut(), screen);
            result
        }
    }

    pub fn blank_like(&self) -> Result<Self, &'static str> {
        Self::new(self.dc, self.width as i32, self.height as i32)
    }

    pub fn compose(&self, frame: &mut Self, dirty: RECT, selections: &[Shape<'_>]) {
        let len = self.width * self.height;
        let columns = width(dirty) as usize;
        let mut scans: Vec<_> = selections.iter().map(|shape| shape.scan(dirty)).collect();
        let mut spans = Vec::new();

        // Flush the previous presentation before writing the DIB's pixels directly.
        unsafe {
            GdiFlush();
            let pixels = std::slice::from_raw_parts(self.pixels.as_ptr(), len);
            let output = std::slice::from_raw_parts_mut(frame.pixels.as_ptr(), len);
            for y in dirty.top..dirty.bottom {
                let start = y as usize * self.width + dirty.left as usize;
                let pixels = &pixels[start..start + columns];
                let output = &mut output[start..start + columns];
                spans.clear();
                for scan in &mut scans {
                    spans.extend_from_slice(scan.spans(y));
                }
                if scans.len() > 1 {
                    spans.sort_unstable_by_key(|span| span.start);
                }
                let mut cursor = 0;
                for span in &spans {
                    let right = (span.end - dirty.left) as usize;
                    if right > cursor {
                        let left = ((span.start - dirty.left) as usize).max(cursor);
                        dim_pixels(&mut output[cursor..left], &pixels[cursor..left]);
                        output[left..right].copy_from_slice(&pixels[left..right]);
                        cursor = right;
                    }
                }
                dim_pixels(&mut output[cursor..], &pixels[cursor..]);
            }
        }
    }

    pub fn capture_image(&self, shape: Shape<'_>, clip: RECT) -> Result<RgbaImage, &'static str> {
        let region = intersect(shape.bounds(), clip);
        let mut image = RgbaImage::new(width(region) as u32, height(region) as u32)?;
        image.write_tile(self.snapshot_pixels(), self.width, shape, region, (0, 0));
        Ok(image)
    }

    pub fn capture_collage(&self, tiles: &[Tile], clip: RECT) -> Result<RgbaImage, &'static str> {
        let layout = Layout::pack(
            tiles
                .iter()
                .map(|tile| intersect(tile.shape().bounds(), clip)),
        )?;
        let mut image = RgbaImage::new(layout.width, layout.height)?;
        let pixels = self.snapshot_pixels();
        for (tile, placement) in tiles.iter().zip(layout.tiles) {
            image.write_tile(
                pixels,
                self.width,
                tile.shape(),
                placement.region,
                (placement.x, placement.y),
            );
        }
        Ok(image)
    }

    fn snapshot_pixels(&self) -> &[u32] {
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts(self.pixels.as_ptr(), self.width * self.height)
        }
    }
}

pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl RgbaImage {
    pub fn write_png(&self, output: impl Write) -> Result<(), png::EncodingError> {
        let mut encoder = png::Encoder::new(output, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fastest);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&self.pixels)?;
        writer.finish()
    }

    fn opaque_clipboard(&self) -> Result<ClipboardImage, &'static str> {
        let cols = self.width as usize;
        let rows = self.height as usize;
        let stride = (3 * cols + 3) & !3;
        let image_size = rows * stride;
        let header_size = size_of::<BITMAPINFOHEADER>();

        let bitmap = ClipboardFormat::new(CF_DIB, header_size + image_size)?;
        bitmap.write(|bytes| unsafe {
            bytes.cast::<BITMAPINFOHEADER>().write(BITMAPINFOHEADER {
                biSize: header_size as u32,
                biWidth: cols as i32,
                biHeight: rows as i32,
                biPlanes: 1,
                biBitCount: 24,
                biCompression: BI_RGB,
                biSizeImage: image_size as u32,
                ..std::mem::zeroed()
            });
            let output = std::slice::from_raw_parts_mut(bytes.add(header_size), image_size);
            // CF_DIB uses bottom-up BGR rows padded to a multiple of four bytes.
            for (row, output) in output.chunks_exact_mut(stride).enumerate() {
                let start = (rows - row - 1) * cols * 4;
                let source = &self.pixels[start..start + cols * 4];
                let (output, _) = output[..cols * 3].as_chunks_mut::<3>();
                let (source, _) = source.as_chunks::<4>();
                for (dst, &[r, g, b, _]) in output.iter_mut().zip(source) {
                    *dst = [b, g, r];
                }
            }
        })?;
        Ok(ClipboardImage {
            primary: bitmap,
            alternate: None,
        })
    }

    fn new(width: u32, height: u32) -> Result<Self, &'static str> {
        // Windows stores the bitmap dimensions in signed fields and the byte length in a DWORD.
        const TOO_LARGE: &str = "The image is too large to copy.";
        if width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(TOO_LARGE);
        }
        let len = width
            .checked_mul(height)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or(TOO_LARGE)? as usize;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(len).map_err(|_| TOO_LARGE)?;
        pixels.resize(len, 0);
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    fn write_tile(
        &mut self,
        source: &[u32],
        source_width: usize,
        shape: Shape<'_>,
        region: RECT,
        position: (u32, u32),
    ) {
        let (x, top) = (position.0 as usize, position.1 as usize);
        let mut scan = shape.scan(region);
        for y in region.top..region.bottom {
            let row = (top + (y - region.top) as usize) * self.width as usize + x;
            let source_row = y as usize * source_width;
            for span in scan.spans(y) {
                let left = row + (span.start - region.left) as usize;
                let right = row + (span.end - region.left) as usize;
                let source =
                    &source[source_row + span.start as usize..source_row + span.end as usize];
                let output = self.pixels[left * 4..right * 4].as_chunks_mut::<4>().0;
                for (pixel, dst) in source.iter().zip(output) {
                    let [b, g, r, _] = pixel.to_le_bytes();
                    *dst = [r, g, b, 255];
                }
            }
        }
    }

    pub fn to_clipboard(&self, opaque: bool) -> Result<ClipboardImage, &'static str> {
        if opaque {
            return self.opaque_clipboard();
        }
        let rgba = &self.pixels;
        let header_size = size_of::<BITMAPV5HEADER>();
        let bitmap = ClipboardFormat::new(CF_DIBV5, header_size + rgba.len())?;
        bitmap.write(|bytes| unsafe {
            bytes.cast::<BITMAPV5HEADER>().write(BITMAPV5HEADER {
                bV5Size: header_size as u32,
                bV5Width: self.width as i32,
                bV5Height: -(self.height as i32),
                bV5Planes: 1,
                bV5BitCount: 32,
                bV5Compression: BI_BITFIELDS,
                bV5SizeImage: rgba.len() as u32,
                bV5RedMask: 0x00ff0000,
                bV5GreenMask: 0x0000ff00,
                bV5BlueMask: 0x000000ff,
                bV5AlphaMask: 0xff000000,
                bV5CSType: LCS_sRGB as u32,
                bV5Intent: LCS_GM_IMAGES as u32,
                ..std::mem::zeroed()
            });
            let output = std::slice::from_raw_parts_mut(bytes.add(header_size), rgba.len());
            for (&[r, g, b, a], dst) in rgba
                .as_chunks::<4>()
                .0
                .iter()
                .zip(output.as_chunks_mut::<4>().0)
            {
                *dst = [b, g, r, a];
            }
        })?;

        let png = self.clipboard_png();
        Ok(match png {
            Some(png) => ClipboardImage {
                primary: png,
                alternate: Some(bitmap),
            },
            None => ClipboardImage {
                primary: bitmap,
                alternate: None,
            },
        })
    }

    fn clipboard_png(&self) -> Option<ClipboardFormat> {
        let id = unsafe { RegisterClipboardFormatW(w!("PNG")) };
        if id == 0 {
            return None;
        }
        let mut png = Vec::new();
        self.write_png(&mut png).ok()?;
        let format = ClipboardFormat::new(id, png.len()).ok()?;
        format
            .write(|data| unsafe { data.copy_from_nonoverlapping(png.as_ptr(), png.len()) })
            .ok()?;
        Some(format)
    }
}

pub fn text_alpha(
    hwnd: HWND,
    text: &[u16],
    size: i32,
    limit: (i32, i32),
) -> Result<(u32, u32, Vec<u8>), &'static str> {
    let error = "Could not draw the text.";
    unsafe {
        let dc = GetDC(hwnd);
        if dc.is_null() {
            return Err(error);
        }
        let font = CreateFontW(
            -size,
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            ANTIALIASED_QUALITY as u32,
            DEFAULT_PITCH as u32,
            w!("Segoe UI"),
        );
        if font.is_null() {
            ReleaseDC(hwnd, dc);
            return Err(error);
        }
        let previous = SelectObject(dc, font);
        let flags = DT_NOPREFIX | DT_EXPANDTABS;
        let mut area = RECT {
            left: 0,
            top: 0,
            right: limit.0,
            bottom: limit.1,
        };
        DrawTextW(
            dc,
            text.as_ptr(),
            text.len() as i32,
            &mut area,
            flags | DT_CALCRECT,
        );
        SelectObject(dc, previous);
        let w = area.right.saturating_add(2).clamp(1, limit.0.max(1));
        let h = area.bottom.saturating_add(2).clamp(1, limit.1.max(1));
        let surface = Surface::new(dc, w, h);
        ReleaseDC(hwnd, dc);
        let result = surface.map(|surface| {
            let old = SelectObject(surface.dc, font);
            PatBlt(surface.dc, 0, 0, w, h, BLACKNESS);
            SetBkMode(surface.dc, TRANSPARENT as i32);
            SetTextColor(surface.dc, 0x00ffffff);
            let mut area = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            DrawTextW(
                surface.dc,
                text.as_ptr(),
                text.len() as i32,
                &mut area,
                flags,
            );
            SelectObject(surface.dc, old);
            let alpha = surface
                .snapshot_pixels()
                .iter()
                .map(|pixel| (*pixel & 0xff) as u8)
                .collect();
            (w as u32, h as u32, alpha)
        });
        DeleteObject(font);
        result
    }
}

fn dim_pixels(output: &mut [u32], pixels: &[u32]) {
    for (dst, src) in output.iter_mut().zip(pixels) {
        *dst = (src & 0x00fe_fefe) >> 1;
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

pub enum ClipboardStatus {
    Busy,
    Copied,
    Failed,
}

pub struct ClipboardImage {
    primary: ClipboardFormat,
    alternate: Option<ClipboardFormat>,
}

impl ClipboardImage {
    pub fn publish(&mut self, owner: HWND) -> ClipboardStatus {
        unsafe {
            if OpenClipboard(owner) == 0 {
                return ClipboardStatus::Busy;
            }
            let mut success = false;
            if EmptyClipboard() != 0 {
                success = self.primary.publish();
                if let Some(alternate) = &mut self.alternate {
                    success |= alternate.publish();
                }
            }
            CloseClipboard();
            if success {
                ClipboardStatus::Copied
            } else {
                ClipboardStatus::Failed
            }
        }
    }
}

struct ClipboardFormat {
    id: u32,
    memory: HGLOBAL,
}

impl ClipboardFormat {
    fn new(id: u32, size: usize) -> Result<Self, &'static str> {
        let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, size) };
        if memory.is_null() {
            return Err("Could not allocate the clipboard image.");
        }
        Ok(Self { id, memory })
    }

    fn write(&self, write: impl FnOnce(*mut u8)) -> Result<(), &'static str> {
        let data = unsafe { GlobalLock(self.memory).cast::<u8>() };
        if data.is_null() {
            return Err("Could not write the clipboard image.");
        }
        write(data);
        unsafe { GlobalUnlock(self.memory) };
        Ok(())
    }

    unsafe fn publish(&mut self) -> bool {
        if unsafe { SetClipboardData(self.id, self.memory) }.is_null() {
            return false;
        }
        self.memory = null_mut();
        true
    }
}

impl Drop for ClipboardFormat {
    fn drop(&mut self) {
        if !self.memory.is_null() {
            unsafe { GlobalFree(self.memory) };
        }
    }
}
