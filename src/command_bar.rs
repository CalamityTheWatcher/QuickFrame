use crate::collage::Handle;
use crate::mask::{Mode, Shape};
use crate::raster::{height, width};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{COLORREF, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW};
use windows_sys::core::{PCWSTR, w};

pub const OUTLINE_PADDING: i32 = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Dropdown,
    Collage,
    Mask(Mode),
}

pub struct CommandBar {
    bounds: RECT,
    dropdown: RECT,
    collage: RECT,
    menu: RECT,
    dpi: i32,
    palette: Palette,
    pub mode: Mode,
    pub pressed: Option<Control>,
    pub menu_open: bool,
    focused: Option<Mode>,
    hovered: Option<Control>,
}

impl CommandBar {
    pub fn new(desktop: RECT, monitor: HMONITOR, dpi: u32, mode: Mode) -> Self {
        let dpi = dpi.max(96) as i32;
        let work = unsafe {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..std::mem::zeroed()
            };
            if GetMonitorInfoW(monitor, &mut info) != 0 {
                info.rcWork
            } else {
                desktop
            }
        };
        let scale = |size| scale(size, dpi);
        let bar_width = scale(154).min(width(work));
        let bar_height = scale(44).min(height(work));
        let work_left = work.left - desktop.left;
        let left = work_left + (width(work) - bar_width) / 2;
        let top = work.top - desktop.top + scale(18).min(height(work) - bar_height);
        let bounds = rect(left, top, bar_width, bar_height);
        let inner = inset(bounds, scale(6));
        let dropdown = RECT {
            right: (inner.left + scale(76)).min(inner.right),
            ..inner
        };
        let collage = RECT {
            left: (dropdown.right + scale(6)).min(inner.right),
            ..inner
        };
        let menu_width = scale(148).min(width(work));
        let menu = rect(
            (bounds.left - scale(8)).clamp(work_left, work_left + width(work) - menu_width),
            bounds.bottom + scale(4),
            menu_width,
            scale(10) + Mode::ALL.len() as i32 * scale(32),
        );
        Self {
            bounds,
            dropdown,
            collage,
            menu,
            dpi,
            palette: Palette::for_system(),
            mode,
            pressed: None,
            menu_open: false,
            focused: None,
            hovered: None,
        }
    }

    pub fn hit(&self, point: POINT) -> Option<Control> {
        if unsafe { PtInRect(&self.dropdown, point) } != 0 {
            return Some(Control::Dropdown);
        }
        if unsafe { PtInRect(&self.collage, point) } != 0 {
            return Some(Control::Collage);
        }
        if self.menu_open {
            return Mode::ALL
                .into_iter()
                .find(|&mode| unsafe { PtInRect(&self.menu_row(mode), point) != 0 })
                .map(Control::Mask);
        }
        None
    }

    pub fn update_hover(&mut self, point: POINT) -> bool {
        let hovered = self.hit(point);
        let changed = self.hovered != hovered;
        self.hovered = hovered;
        if changed {
            self.focused = None;
        }
        changed
    }

    pub fn show_menu(&mut self, show: bool) {
        self.menu_open = show;
        self.focused = None;
        if matches!(self.hovered, Some(Control::Mask(_))) {
            self.hovered = None;
        }
    }

    pub fn focus_item(&mut self, by: i32) {
        if self.menu_open {
            let index = (self.focused_mode() as i32 + by).rem_euclid(Mode::ALL.len() as i32);
            self.focused = Some(Mode::ALL[index as usize]);
            self.hovered = None;
        } else {
            self.show_menu(true);
        }
    }

    pub fn focused_mode(&self) -> Mode {
        self.focused.unwrap_or(match self.hovered {
            Some(Control::Mask(mode)) => mode,
            _ => self.mode,
        })
    }

    fn menu_row(&self, mode: Mode) -> RECT {
        let pad = scale(5, self.dpi);
        let row_height = scale(32, self.dpi);
        rect(
            self.menu.left + pad,
            self.menu.top + pad + row_height * mode as i32,
            (width(self.menu) - pad * 2).max(1),
            row_height,
        )
    }

    pub fn paint_bounds(&self) -> RECT {
        RECT {
            left: self.menu.left.min(self.bounds.left),
            right: self.menu.right.max(self.bounds.right),
            bottom: self.menu.bottom + scale(3, self.dpi),
            ..self.bounds
        }
    }

    pub fn paint(&self, dc: HDC, dirty: RECT, collage_tiles: Option<usize>) {
        let paint = self.paint_bounds();
        if dirty.left >= paint.right
            || dirty.right <= paint.left
            || dirty.top >= paint.bottom
            || dirty.bottom <= paint.top
        {
            return;
        }
        unsafe {
            let saved = SaveDC(dc);
            if saved == 0 {
                return;
            }
            SelectObject(dc, GetStockObject(DC_BRUSH));
            SelectObject(dc, GetStockObject(NULL_PEN));
            SetBkMode(dc, TRANSPARENT as i32);

            self.paint_panel(dc, self.bounds, self.palette.toolbar, self.palette.stroke);
            self.paint_button(dc, Control::Dropdown, self.dropdown);
            self.paint_collage(dc, collage_tiles);
            if self.menu_open {
                self.paint_panel(dc, self.menu, self.palette.panel, self.palette.menu_stroke);
                for mode in Mode::ALL {
                    self.paint_button(dc, Control::Mask(mode), self.menu_row(mode));
                }
            }
            RestoreDC(dc, saved);
        }
    }

    unsafe fn paint_collage(&self, dc: HDC, tiles: Option<usize>) {
        let s = |size| scale(size, self.dpi);
        let palette = self.palette;
        let bounds = self.collage;
        let hovered = self.hovered == Some(Control::Collage);
        let active = tiles.is_some();
        let background = if hovered && self.pressed == Some(Control::Collage) {
            palette.button_pressed
        } else if hovered {
            palette.button_hover
        } else if active {
            palette.selected_row
        } else {
            palette.button
        };
        let border = if active || hovered {
            palette.focus
        } else {
            palette.stroke
        };
        unsafe {
            rounded_box(dc, bounds, s(7), border);
            rounded_box(dc, inset(bounds, 1), s(6), background);
            if let Some(count) = tiles.filter(|&count| count > 0) {
                let glyph = centered_glyph(bounds, s(8), s(16));
                paint_tick(
                    dc,
                    glyph.left + width(glyph) / 2,
                    glyph.top + height(glyph) / 2,
                    self.dpi,
                    palette.text,
                );
                let count: Vec<u16> = count.to_string().encode_utf16().chain([0]).collect();
                label(
                    dc,
                    count.as_ptr(),
                    RECT {
                        left: glyph.right + s(2),
                        right: bounds.right - s(4),
                        ..bounds
                    },
                    s(12),
                    FW_SEMIBOLD,
                    palette.text,
                    DT_CENTER,
                );
            } else {
                let glyph = centered_glyph(bounds, (width(bounds) - s(18)) / 2, s(18));
                paint_grid(dc, glyph, self.dpi, palette.text);
            }
        }
    }

    unsafe fn paint_panel(&self, dc: HDC, bounds: RECT, surface: COLORREF, border: COLORREF) {
        let s = |size| scale(size, self.dpi);
        let palette = self.palette;
        let mut shadow = bounds;
        unsafe {
            OffsetRect(&mut shadow, 0, s(3));
            rounded_box(dc, shadow, s(10), palette.shadow);
            rounded_box(dc, bounds, s(10), border);
            rounded_box(dc, inset(bounds, 1), s(9), surface);
        }
    }

    unsafe fn paint_button(&self, dc: HDC, control: Control, bounds: RECT) {
        let s = |size| scale(size, self.dpi);
        let palette = self.palette;
        let current = control == Control::Mask(self.mode);
        let dropdown = control == Control::Dropdown;
        let hovered = self.hovered == Some(control);
        let focused = self
            .focused
            .is_some_and(|mode| control == Control::Mask(mode));
        let background = if hovered && self.pressed == Some(control) {
            palette.button_pressed
        } else if hovered || focused {
            palette.button_hover
        } else if current {
            palette.selected_row
        } else if dropdown {
            palette.button
        } else {
            palette.panel
        };
        let foreground = if current && !hovered && !focused {
            palette.selected_text
        } else {
            palette.text
        };
        let mode = match control {
            Control::Dropdown => self.mode,
            Control::Mask(mode) => mode,
            Control::Collage => return,
        };
        unsafe {
            if dropdown {
                let border = if self.menu_open || hovered {
                    palette.focus
                } else {
                    palette.stroke
                };
                rounded_box(dc, bounds, s(7), border);
                rounded_box(dc, inset(bounds, 1), s(6), background);
                let glyph = centered_glyph(bounds, s(15), s(17));
                paint_glyph(dc, mode, glyph, foreground);
                paint_divider(dc, bounds, self.dpi, palette.stroke);
                paint_chevron(dc, bounds, self.dpi, foreground, self.menu_open);
                return;
            }

            if focused {
                rounded_box(dc, bounds, s(5), palette.focus);
            }
            if current || hovered || focused {
                rounded_box(dc, inset(bounds, 1), s(5), background);
            }
            let glyph = centered_glyph(bounds, s(9), s(15));
            paint_glyph(dc, mode, glyph, foreground);
            let title = match mode {
                Mode::Rectangle => w!("Rectangle"),
                Mode::Circle => w!("Circle"),
                Mode::Freeform => w!("Freeform"),
            };
            label(
                dc,
                title,
                RECT {
                    left: glyph.right + s(10),
                    right: bounds.right - s(24),
                    ..bounds
                },
                s(14),
                FW_MEDIUM,
                foreground,
                DT_LEFT,
            );
            if current {
                paint_check(dc, bounds, self.dpi, foreground);
            }
        }
    }

    pub fn paint_outline(&self, dc: HDC, shape: Shape<'_>) {
        let Shape::Rectangle(region) = shape else {
            unsafe {
                stroke_shape(dc, shape, 3, color(0x181818));
                stroke_shape(dc, shape, 1, self.palette.selection);
            }
            return;
        };
        if width(region) <= 0 || height(region) <= 0 {
            return;
        }
        unsafe {
            FrameRect(
                dc,
                &inset(region, -OUTLINE_PADDING),
                GetStockObject(BLACK_BRUSH),
            );
            FrameRect(dc, &inset(region, -2), GetStockObject(WHITE_BRUSH));
            let brush = CreateSolidBrush(self.palette.selection);
            if !brush.is_null() {
                FrameRect(dc, &inset(region, -1), brush);
                DeleteObject(brush);
            }
        }
    }

    pub fn handle_hit_radius(&self) -> i32 {
        scale(7, self.dpi)
    }

    pub fn paint_handles(&self, dc: HDC, bounds: RECT) {
        let radius = scale(3, self.dpi);
        unsafe {
            let fill = CreateSolidBrush(self.palette.selection);
            if fill.is_null() {
                return;
            }
            let edge = GetStockObject(BLACK_BRUSH);
            FrameRect(dc, &bounds, fill);
            for handle in Handle::ALL {
                let point = handle.point(bounds);
                let square = rect(
                    point.x - radius,
                    point.y - radius,
                    2 * radius + 1,
                    2 * radius + 1,
                );
                FillRect(dc, &square, edge);
                FillRect(dc, &inset(square, 1), fill);
            }
            DeleteObject(fill);
        }
    }
}

#[derive(Clone, Copy)]
struct Palette {
    toolbar: COLORREF,
    panel: COLORREF,
    stroke: COLORREF,
    menu_stroke: COLORREF,
    shadow: COLORREF,
    text: COLORREF,
    selected_row: COLORREF,
    selected_text: COLORREF,
    button: COLORREF,
    button_hover: COLORREF,
    button_pressed: COLORREF,
    focus: COLORREF,
    selection: COLORREF,
}

impl Palette {
    fn for_system() -> Self {
        unsafe {
            let mut contrast = HIGHCONTRASTW {
                cbSize: size_of::<HIGHCONTRASTW>() as u32,
                dwFlags: 0,
                lpszDefaultScheme: null_mut(),
            };
            if SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                contrast.cbSize,
                (&mut contrast as *mut HIGHCONTRASTW).cast(),
                0,
            ) != 0
                && contrast.dwFlags & HCF_HIGHCONTRASTON != 0
            {
                let background = GetSysColor(COLOR_WINDOW);
                let foreground = GetSysColor(COLOR_WINDOWTEXT);
                let highlight = GetSysColor(COLOR_HIGHLIGHT);
                return Self {
                    toolbar: background,
                    panel: background,
                    stroke: foreground,
                    menu_stroke: foreground,
                    shadow: background,
                    text: foreground,
                    selected_row: highlight,
                    selected_text: GetSysColor(COLOR_HIGHLIGHTTEXT),
                    button: background,
                    button_hover: GetSysColor(COLOR_BTNFACE),
                    button_pressed: GetSysColor(COLOR_BTNFACE),
                    focus: foreground,
                    selection: highlight,
                };
            }

            let mut light = 1u32;
            let mut size = size_of::<u32>() as u32;
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                null_mut(),
                (&mut light as *mut u32).cast(),
                &mut size,
            );
            Self::standard(light != 0)
        }
    }

    fn standard(light: bool) -> Self {
        if light {
            Self {
                toolbar: color(0xf4f4f4),
                panel: color(0xfafafa),
                stroke: color(0xcdcdcd),
                menu_stroke: color(0xcfcfcf),
                shadow: color(0x555555),
                text: color(0x202020),
                selected_row: color(0xe2e2e2),
                selected_text: color(0x181818),
                button: color(0xebebeb),
                button_hover: color(0xe6e6e6),
                button_pressed: color(0xd6d6d6),
                focus: color(0x696969),
                selection: color(0x757575),
            }
        } else {
            Self {
                toolbar: color(0x1f1f1f),
                panel: color(0x2c2c2c),
                stroke: color(0x414143),
                menu_stroke: color(0x191919),
                shadow: color(0x141414),
                text: color(0xf5f5f5),
                selected_row: color(0x333333),
                selected_text: color(0xffffff),
                button: color(0x292929),
                button_hover: color(0x383838),
                button_pressed: color(0x303030),
                focus: color(0xbababa),
                selection: color(0xd0d0d0),
            }
        }
    }
}

const fn color(rgb: u32) -> COLORREF {
    ((rgb & 0xff) << 16) | (rgb & 0x00ff00) | (rgb >> 16)
}

unsafe fn paint_divider(dc: HDC, bounds: RECT, dpi: i32, color: COLORREF) {
    let x = bounds.right - scale(34, dpi);
    let divider = rect(
        x,
        bounds.top + scale(7, dpi),
        1,
        height(bounds) - scale(14, dpi),
    );
    unsafe {
        SetDCBrushColor(dc, color);
        FillRect(dc, &divider, GetStockObject(DC_BRUSH));
    }
}

unsafe fn paint_chevron(dc: HDC, bounds: RECT, dpi: i32, color: COLORREF, up: bool) {
    let x = bounds.right - scale(17, dpi);
    let y = (bounds.top + bounds.bottom) / 2;
    let dx = scale(4, dpi);
    let dy = scale(2, dpi) * if up { -1 } else { 1 };
    let points = [
        POINT {
            x: x - dx,
            y: y - dy,
        },
        POINT { x, y: y + dy },
        POINT {
            x: x + dx,
            y: y - dy,
        },
    ];
    unsafe { paint_mark(dc, &points, color) };
}

unsafe fn paint_check(dc: HDC, bounds: RECT, dpi: i32, color: COLORREF) {
    let x = bounds.right - scale(13, dpi);
    let y = (bounds.top + bounds.bottom) / 2;
    unsafe { paint_tick(dc, x, y, dpi, color) };
}

unsafe fn paint_tick(dc: HDC, x: i32, y: i32, dpi: i32, color: COLORREF) {
    let points = [
        POINT {
            x: x - scale(5, dpi),
            y,
        },
        POINT {
            x: x - scale(2, dpi),
            y: y + scale(3, dpi),
        },
        POINT {
            x: x + scale(5, dpi),
            y: y - scale(4, dpi),
        },
    ];
    unsafe { paint_mark(dc, &points, color) };
}

unsafe fn paint_grid(dc: HDC, bounds: RECT, dpi: i32, color: COLORREF) {
    let gap = scale(3, dpi);
    let size = (width(bounds) - gap) / 2;
    unsafe {
        let brush = CreateSolidBrush(color);
        if brush.is_null() {
            return;
        }
        for y in [bounds.top, bounds.top + size + gap] {
            for x in [bounds.left, bounds.left + size + gap] {
                FrameRect(dc, &rect(x, y, size, size), brush);
            }
        }
        DeleteObject(brush);
    }
}

unsafe fn paint_mark(dc: HDC, points: &[POINT], color: COLORREF) {
    unsafe {
        let previous = SelectObject(dc, GetStockObject(DC_PEN));
        let old_color = SetDCPenColor(dc, color);
        Polyline(dc, points.as_ptr(), points.len() as i32);
        SetDCPenColor(dc, old_color);
        SelectObject(dc, previous);
    }
}

fn centered_glyph(bounds: RECT, inset: i32, size: i32) -> RECT {
    rect(
        bounds.left + inset,
        bounds.top + (height(bounds) - size) / 2,
        size,
        size,
    )
}

fn scale(dips: i32, dpi: i32) -> i32 {
    (dips * dpi + 48) / 96
}

fn rect(x: i32, y: i32, width: i32, height: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + width,
        bottom: y + height,
    }
}

fn inset(rect: RECT, pixels: i32) -> RECT {
    RECT {
        left: rect.left + pixels,
        top: rect.top + pixels,
        right: rect.right - pixels,
        bottom: rect.bottom - pixels,
    }
}

unsafe fn rounded_box(dc: HDC, rect: RECT, radius: i32, color: COLORREF) {
    unsafe {
        SetDCBrushColor(dc, color);
        RoundRect(
            dc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            radius * 2,
            radius * 2,
        );
    }
}

unsafe fn label(
    dc: HDC,
    text: PCWSTR,
    mut rect: RECT,
    size: i32,
    weight: FONT_WEIGHT,
    color: COLORREF,
    alignment: DRAW_TEXT_FORMAT,
) {
    unsafe {
        let font = CreateFontW(
            -size,
            0,
            0,
            0,
            weight as i32,
            0,
            0,
            0,
            u32::from(DEFAULT_CHARSET),
            u32::from(OUT_DEFAULT_PRECIS),
            u32::from(CLIP_DEFAULT_PRECIS),
            u32::from(CLEARTYPE_QUALITY),
            u32::from(DEFAULT_PITCH),
            w!("Segoe UI"),
        );
        let old = if font.is_null() {
            null_mut()
        } else {
            SelectObject(dc, font)
        };
        SetTextColor(dc, color);
        DrawTextW(
            dc,
            text,
            -1,
            &mut rect,
            alignment | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        if !font.is_null() {
            if !old.is_null() {
                SelectObject(dc, old);
            }
            DeleteObject(font);
        }
    }
}

unsafe fn paint_glyph(dc: HDC, mode: Mode, bounds: RECT, color: COLORREF) {
    let points = [
        POINT {
            x: bounds.left,
            y: bounds.top + height(bounds) / 2,
        },
        POINT {
            x: bounds.left + width(bounds) / 3,
            y: bounds.top,
        },
        POINT {
            x: bounds.right - 1,
            y: bounds.top + height(bounds) / 4,
        },
        POINT {
            x: bounds.right - 2,
            y: bounds.bottom - 2,
        },
        POINT {
            x: bounds.left + width(bounds) / 4,
            y: bounds.bottom - 1,
        },
        POINT {
            x: bounds.left,
            y: bounds.top + height(bounds) / 2,
        },
    ];
    let shape = match mode {
        Mode::Rectangle => Shape::Rectangle(bounds),
        Mode::Circle => Shape::Ellipse(bounds),
        Mode::Freeform => Shape::Freeform {
            points: &points,
            bounds,
        },
    };
    unsafe { stroke_shape(dc, shape, (width(bounds) / 12).max(1), color) };
}

unsafe fn stroke_shape(dc: HDC, shape: Shape<'_>, thickness: i32, color: COLORREF) {
    unsafe {
        let pen = CreatePen(PS_SOLID, thickness, color);
        if pen.is_null() {
            return;
        }
        let previous_pen = SelectObject(dc, pen);
        let previous_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
        let bounds = shape.bounds();
        match shape {
            Shape::Rectangle(_) => {
                Rectangle(dc, bounds.left, bounds.top, bounds.right, bounds.bottom);
            }
            Shape::Ellipse(_) if width(bounds) > 0 && height(bounds) > 0 => {
                Ellipse(dc, bounds.left, bounds.top, bounds.right, bounds.bottom);
            }
            Shape::Freeform { points, .. } if points.len() >= 2 => {
                Polyline(dc, points.as_ptr(), points.len() as i32);
            }
            _ => {}
        }
        SelectObject(dc, previous_brush);
        SelectObject(dc, previous_pen);
        DeleteObject(pen);
    }
}
