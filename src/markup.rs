use crate::collage::{Action, Edit, Handle};
use crate::markup_art::{Draft, Ink, Layer, Shape, photo};
use crate::mask::intersect;
use crate::raster::{ClipboardImage, RgbaImage, height, text_alpha, width};
use std::collections::{HashSet, VecDeque};
use std::mem::replace;
use std::path::Path;
use std::ptr::{null, null_mut};
use tiny_skia::{Paint, Pixmap, Rect, Transform};
use windows_sys::Win32::Foundation::{COLORREF, HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

const CANVAS_BORDER: i32 = 100;
const HISTORY_LIMIT: usize = 64;
const HISTORY_BYTES: usize = 128 * 1024 * 1024;
const INKS: [Ink; 8] = [
    [233, 48, 63],
    [250, 158, 57],
    [240, 206, 67],
    [118, 214, 113],
    [66, 178, 246],
    [176, 121, 245],
    [248, 248, 248],
    [22, 22, 22],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Select,
    Draw,
    Text,
    Shape,
    Erase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Button {
    Tool(Tool),
    Shapes,
    Colors,
    Shape(Shape),
    Ink(usize),
    Smaller,
    Size,
    Larger,
    Copy,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Shapes,
    Colors,
}

enum Gesture {
    Draw(Draft),
    Erase {
        last: POINT,
        before: Snapshot,
    },
    Adjust {
        index: usize,
        edit: Edit,
        before: Snapshot,
    },
}

struct Snapshot {
    layers: Vec<Layer>,
    selected: Option<usize>,
}

struct TextEntry {
    window: HWND,
    bounds: RECT,
    start: POINT,
    size: i32,
    ink: Ink,
}

impl Drop for TextEntry {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.window) };
    }
}

pub struct Editor {
    original: RgbaImage,
    opaque: bool,
    work: RECT,
    canvas: RECT,
    canvas_frame: RECT,
    bar: RECT,
    layout: Vec<(Button, RECT)>,
    scale: f32,
    base: Pixmap,
    frame: Pixmap,
    bgr: Vec<u8>,
    layers: Vec<Layer>,
    undo: VecDeque<Snapshot>,
    redo: Vec<Snapshot>,
    selected: Option<usize>,
    gesture: Option<Gesture>,
    text: Option<TextEntry>,
    tool: Tool,
    shape: Shape,
    ink: Ink,
    brush: i32,
    eraser: i32,
    font: i32,
    menu: Option<Menu>,
    hover: Option<Button>,
}

impl Editor {
    pub fn new(
        original: RgbaImage,
        opaque: bool,
        work: RECT,
        dpi: u32,
    ) -> Result<Self, &'static str> {
        let scale = (dpi.max(96) as f32 / 96.0).min((width(work) - 16).max(1) as f32 / 400.0);
        let s = |value: i32| (value as f32 * scale).round().max(1.0) as i32;
        let controls = [
            (Button::Tool(Tool::Select), 34),
            (Button::Tool(Tool::Draw), 34),
            (Button::Tool(Tool::Text), 34),
            (Button::Shapes, 45),
            (Button::Colors, 34),
            (Button::Tool(Tool::Erase), 34),
            (Button::Smaller, 25),
            (Button::Size, 32),
            (Button::Larger, 25),
            (Button::Copy, 35),
        ];
        let bar_width = controls.iter().map(|(_, w)| s(*w)).sum::<i32>() + s(3) * 9 + s(12);
        let bar_height = s(42);
        let bar_gap = s(8);
        let area_top = work.top + s(16) + bar_height + bar_gap;
        let area = rect(
            work.left + s(21),
            area_top,
            (width(work) - s(42)).max(1),
            (work.bottom - area_top - s(24)).max(1),
        );
        let border = CANVAS_BORDER.min(width(area).min(height(area)) / 4);
        let area = inset(area, border);
        let ratio = (width(area).min(1800) as f32 / original.width as f32)
            .min(height(area).min(1150) as f32 / original.height as f32)
            .min(4.0);
        let w = (original.width as f32 * ratio).round().max(1.0) as i32;
        let h = (original.height as f32 * ratio).round().max(1.0) as i32;
        let canvas = rect(
            area.left + (width(area) - w) / 2,
            area.top + (height(area) - h) / 2,
            w,
            h,
        );
        let canvas_frame = inset(canvas, -border);
        let bar = rect(
            (canvas_frame.left + (width(canvas_frame) - bar_width) / 2)
                .clamp(work.left, (work.right - bar_width).max(work.left)),
            canvas_frame.top - bar_gap - bar_height,
            bar_width,
            bar_height,
        );
        let mut x = bar.left + s(6);
        let layout = controls
            .into_iter()
            .map(|(button, w)| {
                let bounds = rect(x, bar.top + s(5), s(w), s(32));
                x = bounds.right + s(3);
                (button, bounds)
            })
            .collect();
        let base = photo(&original, w as u32, h as u32, true)
            .ok_or("Could not open the markup canvas.")?;
        let frame = base.clone();
        let bgr = vec![0; base.data().len()];
        Ok(Self {
            original,
            opaque,
            work,
            canvas,
            canvas_frame,
            bar,
            layout,
            scale,
            base,
            frame,
            bgr,
            layers: Vec::new(),
            undo: VecDeque::new(),
            redo: Vec::new(),
            selected: None,
            gesture: None,
            text: None,
            tool: Tool::Select,
            shape: Shape::Rectangle,
            ink: INKS[0],
            brush: 5,
            eraser: 28,
            font: 28,
            menu: None,
            hover: None,
        })
    }

    fn s(&self, value: i32) -> i32 {
        (value as f32 * self.scale).round().max(1.0) as i32
    }

    pub fn text_window(&self) -> Option<HWND> {
        self.text.as_ref().map(|entry| entry.window)
    }
    pub fn dragging(&self) -> bool {
        self.gesture.is_some()
    }
    pub fn discard_gesture(&mut self) {
        if let Some(Gesture::Erase { before, .. } | Gesture::Adjust { before, .. }) =
            self.gesture.take()
        {
            self.layers = before.layers;
            self.selected = before.selected;
        }
    }
    pub fn canvas(&self) -> RECT {
        self.canvas
    }

    pub fn over_canvas(&self, point: POINT) -> bool {
        contains(self.canvas, point)
    }

    pub fn apply_window_region(&self, hwnd: HWND) -> Result<(), &'static str> {
        const ERR: &str = "Could not update the markup window.";
        let parts = [
            Some((self.bar, self.s(10))),
            self.menu.map(|menu| (self.menu_bounds(menu), self.s(8))),
            self.text.as_ref().map(|entry| (entry.bounds, 0)),
        ];
        unsafe {
            // The borderless popup shares its window origin with the editor's client coordinates.
            let region = CreateRectRgnIndirect(&self.canvas_frame);
            if region.is_null() {
                return Err(ERR);
            }
            for (bounds, radius) in parts.into_iter().flatten() {
                let part = if radius == 0 {
                    CreateRectRgnIndirect(&bounds)
                } else {
                    CreateRoundRectRgn(
                        bounds.left,
                        bounds.top,
                        bounds.right,
                        bounds.bottom,
                        radius * 2,
                        radius * 2,
                    )
                };
                if part.is_null() {
                    DeleteObject(region);
                    return Err(ERR);
                }
                let result = CombineRgn(region, region, part, RGN_OR);
                DeleteObject(part);
                if result == ERROR {
                    DeleteObject(region);
                    return Err(ERR);
                }
            }
            if SetWindowRgn(hwnd, region, 1) == 0 {
                DeleteObject(region);
                return Err(ERR);
            }
        }
        Ok(())
    }

    fn image_bounds(&self) -> RECT {
        rect(
            0,
            0,
            self.original.width as i32,
            self.original.height as i32,
        )
    }

    fn point(&self, point: POINT) -> POINT {
        let b = self.image_bounds();
        POINT {
            x: ((i64::from(point.x - self.canvas.left) * i64::from(b.right))
                / i64::from(width(self.canvas))) as i32,
            y: ((i64::from(point.y - self.canvas.top) * i64::from(b.bottom))
                / i64::from(height(self.canvas))) as i32,
        }
    }

    fn clamped_point(&self, point: POINT) -> POINT {
        let p = self.point(point);
        POINT {
            x: p.x.clamp(0, self.original.width as i32 - 1),
            y: p.y.clamp(0, self.original.height as i32 - 1),
        }
    }

    fn transform_action(&self, world: POINT, display: POINT) -> Option<(usize, Action)> {
        if let Some(index) = self.selected
            && let Some(handle) = Handle::hit(
                self.display_bounds(self.layers[index].bounds),
                display,
                self.s(6),
            )
        {
            return Some((index, Action::Resize(handle)));
        }
        self.layers
            .iter()
            .enumerate()
            .rev()
            .find(|(_, layer)| contains(layer.bounds, world))
            .map(|(index, _)| (index, Action::Move))
    }

    pub fn pointer(&self, point: POINT) -> Option<Action> {
        if let Some(Gesture::Adjust { .. }) = self.gesture {
            return None;
        }
        if self.tool == Tool::Select && self.hit(point).is_none() && self.menu.is_none() {
            return self
                .transform_action(self.point(point), point)
                .map(|(_, action)| action);
        }
        None
    }

    pub fn over_controls(&self, point: POINT) -> bool {
        contains(self.bar, point)
            || self
                .menu
                .is_some_and(|menu| contains(self.menu_bounds(menu), point))
    }

    pub fn down(&mut self, hwnd: HWND, point: POINT) -> Result<bool, &'static str> {
        let panels = (self.menu, self.text_window());
        let result = self.press(hwnd, point);
        if result != Ok(true) && panels != (self.menu, self.text_window()) {
            self.apply_window_region(hwnd)?;
        }
        result
    }

    fn press(&mut self, hwnd: HWND, point: POINT) -> Result<bool, &'static str> {
        self.finish_text(hwnd, true)?;
        if let Some(button) = self.hit(point) {
            match button {
                Button::Tool(tool) => {
                    self.tool = tool;
                    self.menu = None;
                    if tool != Tool::Select {
                        self.selected = None;
                    }
                }
                Button::Shapes => {
                    self.menu = (!matches!(self.menu, Some(Menu::Shapes))).then_some(Menu::Shapes)
                }
                Button::Colors => {
                    self.menu = (!matches!(self.menu, Some(Menu::Colors))).then_some(Menu::Colors)
                }
                Button::Shape(shape) => {
                    self.shape = shape;
                    self.tool = Tool::Shape;
                    self.selected = None;
                    self.menu = None;
                }
                Button::Ink(index) => {
                    self.ink = INKS[index];
                    self.menu = None;
                }
                Button::Smaller => self.change_size(-1),
                Button::Larger => self.change_size(1),
                Button::Copy => return Ok(true),
                Button::Size => {}
            }
            return Ok(false);
        }
        if self.menu.take().is_some() {
            return Ok(false);
        }
        let world = self.clamped_point(point);
        if self.tool == Tool::Select {
            if let Some((index, action)) = self.transform_action(self.point(point), point) {
                self.selected = Some(index);
                self.gesture = Some(Gesture::Adjust {
                    index,
                    edit: Edit::new(action, self.point(point), self.layers[index].bounds),
                    before: self.snapshot(),
                });
            } else {
                self.selected = None;
            }
        } else if self.over_canvas(point) {
            self.gesture = match self.tool {
                Tool::Draw => Some(Gesture::Draw(Draft::new(world, None, self.brush, self.ink))),
                Tool::Shape => Some(Gesture::Draw(Draft::new(
                    world,
                    Some(self.shape),
                    self.brush,
                    self.ink,
                ))),
                Tool::Erase => {
                    let before = self.snapshot();
                    self.erase(world, world);
                    Some(Gesture::Erase {
                        last: world,
                        before,
                    })
                }
                Tool::Text => {
                    self.start_text(hwnd, point, world)?;
                    None
                }
                Tool::Select => None,
            };
        }
        Ok(false)
    }

    pub fn moved(&mut self, point: POINT) -> bool {
        let old = self.hover;
        self.hover = self.hit(point);
        let world = self.clamped_point(point);
        let raw = self.point(point);
        let bounds = self.image_bounds();
        match &mut self.gesture {
            Some(Gesture::Draw(draft)) => draft.update(world),
            Some(Gesture::Adjust { index, edit, .. }) => {
                self.layers[*index].bounds = edit.adjust(raw, bounds)
            }
            Some(Gesture::Erase { last, .. }) => {
                let from = *last;
                *last = world;
                self.erase(from, world);
            }
            None => return old != self.hover,
        }
        true
    }

    pub fn clear_hover(&mut self) -> bool {
        self.hover.take().is_some()
    }

    pub fn up(&mut self, point: POINT) {
        if !self.dragging() {
            return;
        }
        self.moved(point);
        match self.gesture.take() {
            Some(Gesture::Draw(draft)) if draft.valid() => {
                if let Some(layer) =
                    Layer::from_draft(draft, self.image_bounds()).filter(|layer| !layer.empty())
                {
                    self.add_layer(layer);
                }
            }
            Some(Gesture::Erase { before, .. }) => {
                self.layers.retain(|layer| !layer.empty());
                self.remember(before);
            }
            Some(Gesture::Adjust { before, .. }) => self.remember(before),
            _ => {}
        }
    }

    pub fn cancel_menu(&mut self) -> bool {
        self.menu.take().is_some()
    }

    pub fn remove_selection(&mut self) {
        if !self.dragging()
            && let Some(index) = self.selected
        {
            let before = self.snapshot();
            self.selected = None;
            self.layers.remove(index);
            self.remember(before);
        }
    }

    pub fn nudge(&mut self, x: i32, y: i32) {
        if !self.dragging()
            && let Some(index) = self.selected
        {
            let before = self.snapshot();
            let area = self.image_bounds();
            let layer = &mut self.layers[index];
            let edit = Edit::new(Action::Move, POINT { x: 0, y: 0 }, layer.bounds);
            layer.bounds = edit.adjust(POINT { x, y }, area);
            self.remember(before);
        }
    }

    fn add_layer(&mut self, layer: Layer) {
        let before = self.snapshot();
        self.layers.push(layer);
        self.remember(before);
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            layers: self.layers.clone(),
            selected: self.selected,
        }
    }

    fn remember(&mut self, before: Snapshot) {
        if self.layers == before.layers {
            self.layers = before.layers;
            return;
        }
        self.redo.clear();
        self.undo.push_back(before);

        // Count only bitmaps retained exclusively by history. Moves share their layer pixels.
        let mut seen: HashSet<_> = self
            .layers
            .iter()
            .map(|layer| std::ptr::from_ref(layer.bitmap()))
            .collect();
        let mut bytes = 0;
        let mut kept = 0;
        for entry in self.undo.iter().rev().take(HISTORY_LIMIT) {
            for layer in &entry.layers {
                let bitmap = layer.bitmap();
                if seen.insert(std::ptr::from_ref(bitmap)) {
                    bytes += bitmap.data().len();
                }
            }
            if kept != 0 && bytes > HISTORY_BYTES {
                break;
            }
            kept += 1;
        }
        self.undo.drain(..self.undo.len() - kept);
    }

    pub fn step_history(&mut self, redo: bool) -> bool {
        if self.dragging() || self.text.is_some() {
            return false;
        }
        let target = if redo {
            self.redo.pop()
        } else {
            self.undo.pop_back()
        };
        let Some(target) = target else {
            return false;
        };
        let selected = target.selected.filter(|_| self.tool == Tool::Select);
        let previous = Snapshot {
            layers: replace(&mut self.layers, target.layers),
            selected: replace(&mut self.selected, selected),
        };
        if redo {
            self.undo.push_back(previous);
        } else {
            self.redo.push(previous);
        }
        true
    }

    fn erase(&mut self, from: POINT, to: POINT) {
        for layer in &mut self.layers {
            layer.erase(from, to, self.eraser);
        }
    }

    fn size(&self) -> Option<i32> {
        match self.tool {
            Tool::Select => None,
            Tool::Draw | Tool::Shape => Some(self.brush),
            Tool::Text => Some(self.font),
            Tool::Erase => Some(self.eraser),
        }
    }

    fn change_size(&mut self, by: i32) {
        match self.tool {
            Tool::Select => {}
            Tool::Draw | Tool::Shape => self.brush = (self.brush + by).clamp(1, 96),
            Tool::Text => self.font = (self.font + 4 * by).clamp(8, 160),
            Tool::Erase => self.eraser = (self.eraser + 4 * by).clamp(4, 192),
        }
    }

    fn start_text(&mut self, hwnd: HWND, point: POINT, world: POINT) -> Result<(), &'static str> {
        let w = self.s(270).min(width(self.work)).max(1);
        let h = self.s(72).min(height(self.work)).max(1);
        let x = point.x.clamp(self.work.left, self.work.right - w);
        let y = point.y.clamp(self.work.top, self.work.bottom - h);
        unsafe {
            let edit = CreateWindowExW(
                WS_EX_CLIENTEDGE,
                w!("Edit"),
                null(),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_TABSTOP
                    | WS_BORDER
                    | ES_MULTILINE as u32
                    | ES_AUTOVSCROLL as u32
                    | ES_WANTRETURN as u32,
                x,
                y,
                w,
                h,
                hwnd,
                null_mut(),
                null_mut(),
                null(),
            );
            if edit.is_null() {
                return Err("Could not open text input.");
            }
            SendMessageW(
                edit,
                WM_SETFONT,
                GetStockObject(DEFAULT_GUI_FONT) as usize,
                1,
            );
            // EM_LIMITTEXT bounds the input without truncating Unicode text at paste time in the renderer.
            SendMessageW(edit, 0x00c5, 2048, 0);
            self.text = Some(TextEntry {
                window: edit,
                bounds: rect(x, y, w, h),
                start: world,
                size: self.font,
                ink: self.ink,
            });
            SetFocus(edit);
        }
        Ok(())
    }

    pub fn finish_text(&mut self, hwnd: HWND, apply: bool) -> Result<(), &'static str> {
        let Some(entry) = self.text.take() else {
            return Ok(());
        };
        let len = unsafe { GetWindowTextLengthW(entry.window) };
        if apply && len > 0 {
            let mut text = vec![0u16; len as usize + 1];
            let read =
                unsafe { GetWindowTextW(entry.window, text.as_mut_ptr(), text.len() as i32) };
            let max = (
                self.original.width as i32 - entry.start.x,
                self.original.height as i32 - entry.start.y,
            );
            let (w, h, alpha) = text_alpha(hwnd, &text[..read as usize], entry.size, max)?;
            if let Some(layer) = Layer::from_text(entry.start, w, h, alpha, entry.ink) {
                self.add_layer(layer);
            }
        }
        drop(entry);
        unsafe { SetFocus(hwnd) };
        Ok(())
    }

    pub fn copy(&self) -> Result<ClipboardImage, &'static str> {
        let edited = self.render_markup()?;
        edited
            .as_ref()
            .unwrap_or(&self.original)
            .to_clipboard(self.opaque)
    }

    pub fn save(&self, path: &Path) -> Result<(), &'static str> {
        let edited = self.render_markup()?;
        crate::save::write_png(path, edited.as_ref().unwrap_or(&self.original))
    }

    fn render_markup(&self) -> Result<Option<RgbaImage>, &'static str> {
        if self.layers.is_empty() {
            return Ok(None);
        }
        let (w, h) = (self.original.width, self.original.height);
        let mut merged =
            photo(&self.original, w, h, false).ok_or("Could not render the markup.")?;
        for layer in &self.layers {
            layer.paint(&mut merged, 1.0, 1.0);
        }
        Ok(Some(RgbaImage {
            width: w,
            height: h,
            pixels: merged.take_demultiplied(),
        }))
    }

    fn display_bounds(&self, area: RECT) -> RECT {
        let (sx, sy) = self.canvas_scale();
        RECT {
            left: self.canvas.left + (area.left as f32 * sx).round() as i32,
            top: self.canvas.top + (area.top as f32 * sy).round() as i32,
            right: self.canvas.left + (area.right as f32 * sx).round() as i32,
            bottom: self.canvas.top + (area.bottom as f32 * sy).round() as i32,
        }
    }

    fn canvas_scale(&self) -> (f32, f32) {
        (
            width(self.canvas) as f32 / self.original.width as f32,
            height(self.canvas) as f32 / self.original.height as f32,
        )
    }

    pub fn paint(&mut self, dc: HDC, dirty: RECT) {
        let visible = intersect(dirty, self.canvas);
        if width(visible) > 0 && height(visible) > 0 {
            self.paint_canvas(dc);
        }
        if width(visible) != width(dirty) || height(visible) != height(dirty) {
            unsafe {
                let saved = SaveDC(dc);
                if saved != 0 {
                    ExcludeClipRect(
                        dc,
                        self.canvas.left,
                        self.canvas.top,
                        self.canvas.right,
                        self.canvas.bottom,
                    );
                    FillRect(dc, &self.canvas_frame, GetStockObject(WHITE_BRUSH));
                    RestoreDC(dc, saved);
                }
            }
        }
        self.paint_controls(dc);
    }

    fn paint_canvas(&mut self, dc: HDC) {
        let (sx, sy) = self.canvas_scale();
        self.frame.data_mut().copy_from_slice(self.base.data());
        for layer in &self.layers {
            layer.paint(&mut self.frame, sx, sy);
        }
        if let Some(Gesture::Draw(draft)) = &self.gesture {
            draft.paint(&mut self.frame, Transform::from_scale(sx, sy));
        }
        if let Some(index) = self.selected {
            let bounds = self.display_bounds(self.layers[index].bounds);
            let local = RECT {
                left: bounds.left - self.canvas.left,
                top: bounds.top - self.canvas.top,
                right: bounds.right - self.canvas.left,
                bottom: bounds.bottom - self.canvas.top,
            };
            for handle in Handle::ALL {
                let at = handle.point(local);
                let r = self.s(3);
                paint_pix(
                    &mut self.frame,
                    at.x - r,
                    at.y - r,
                    r * 2 + 1,
                    [16, 16, 16, 255],
                );
                paint_pix(
                    &mut self.frame,
                    at.x - r + 1,
                    at.y - r + 1,
                    (r * 2 - 1).max(1),
                    [250, 250, 250, 255],
                );
            }
        }
        for (&[r, g, b, _], dst) in self
            .frame
            .data()
            .as_chunks::<4>()
            .0
            .iter()
            .zip(self.bgr.as_chunks_mut::<4>().0)
        {
            *dst = [b, g, r, 0];
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width(self.canvas),
                biHeight: -height(self.canvas),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..unsafe { std::mem::zeroed() }
            },
            ..unsafe { std::mem::zeroed() }
        };
        unsafe {
            StretchDIBits(
                dc,
                self.canvas.left,
                self.canvas.top,
                width(self.canvas),
                height(self.canvas),
                0,
                0,
                width(self.canvas),
                height(self.canvas),
                self.bgr.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
    }

    fn hit(&self, point: POINT) -> Option<Button> {
        if let Some(menu) = self.menu {
            let bounds = self.menu_bounds(menu);
            if contains(bounds, point) {
                return match menu {
                    Menu::Shapes => Shape::ALL
                        .into_iter()
                        .enumerate()
                        .find(|(i, _)| contains(self.shape_cell(*i), point))
                        .map(|(_, shape)| Button::Shape(shape)),
                    Menu::Colors => (0..INKS.len())
                        .find(|&i| contains(self.swatch(i), point))
                        .map(Button::Ink),
                };
            }
        }
        self.layout
            .iter()
            .find(|(_, bounds)| contains(*bounds, point))
            .map(|(button, _)| *button)
    }

    fn menu_bounds(&self, menu: Menu) -> RECT {
        let (button, w, h) = match menu {
            Menu::Shapes => (
                Button::Shapes,
                self.s(10) + self.s(32) * 4,
                self.s(10) + self.s(32) * 2,
            ),
            Menu::Colors => (
                Button::Colors,
                self.s(10) + self.s(29) * 4,
                self.s(10) + self.s(29) * 2,
            ),
        };
        let anchor = self
            .layout
            .iter()
            .find(|(item, _)| *item == button)
            .unwrap()
            .1;
        rect(
            anchor.left.min((self.work.right - w).max(self.work.left)),
            self.bar.bottom + self.s(4),
            w,
            h,
        )
    }

    fn shape_cell(&self, index: usize) -> RECT {
        let m = self.menu_bounds(Menu::Shapes);
        rect(
            m.left + self.s(5) + self.s(32) * (index % 4) as i32,
            m.top + self.s(5) + self.s(32) * (index / 4) as i32,
            self.s(30),
            self.s(30),
        )
    }

    fn swatch(&self, index: usize) -> RECT {
        let m = self.menu_bounds(Menu::Colors);
        rect(
            m.left + self.s(6) + self.s(29) * (index % 4) as i32,
            m.top + self.s(6) + self.s(29) * (index / 4) as i32,
            self.s(25),
            self.s(25),
        )
    }

    fn paint_controls(&self, dc: HDC) {
        unsafe {
            let saved = SaveDC(dc);
            SelectObject(dc, GetStockObject(DC_BRUSH));
            SelectObject(dc, GetStockObject(NULL_PEN));
            SetBkMode(dc, TRANSPARENT as i32);
            round(dc, self.bar, self.s(10), 0x00414141);
            round(dc, inset(self.bar, 1), self.s(9), 0x00222222);
            let font = CreateFontW(
                -self.s(13),
                0,
                0,
                0,
                FW_MEDIUM as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                DEFAULT_PITCH as u32,
                w!("Segoe UI"),
            );
            if !font.is_null() {
                SelectObject(dc, font);
            }
            for &(button, bounds) in &self.layout {
                self.paint_button(dc, button, bounds);
            }
            if let Some(menu) = self.menu {
                let panel = self.menu_bounds(menu);
                round(dc, panel, self.s(8), 0x00414141);
                round(dc, inset(panel, 1), self.s(7), 0x002c2c2c);
                match menu {
                    Menu::Shapes => {
                        for (i, shape) in Shape::ALL.into_iter().enumerate() {
                            self.paint_button(dc, Button::Shape(shape), self.shape_cell(i));
                        }
                    }
                    Menu::Colors => {
                        for (i, ink) in INKS.into_iter().enumerate() {
                            let bounds = self.swatch(i);
                            round(
                                dc,
                                bounds,
                                self.s(4),
                                if ink == self.ink || self.hover == Some(Button::Ink(i)) {
                                    0x00ffffff
                                } else {
                                    0x00636363
                                },
                            );
                            round(dc, inset(bounds, 2), self.s(3), rgb(ink));
                        }
                    }
                }
            }
            RestoreDC(dc, saved);
            if !font.is_null() {
                DeleteObject(font);
            }
        }
    }

    unsafe fn paint_button(&self, dc: HDC, button: Button, bounds: RECT) {
        let active = button == Button::Tool(self.tool)
            || (button == Button::Shapes && self.tool == Tool::Shape)
            || (button == Button::Shape(self.shape) && self.tool == Tool::Shape);
        let hot = self.hover == Some(button);
        let color = if button == Button::Copy {
            0x00404040
        } else if active {
            0x00444444
        } else if hot {
            0x00373737
        } else {
            0
        };
        unsafe {
            if color != 0 {
                round(dc, bounds, self.s(5), color);
            }
            if button == Button::Colors {
                let dot = self.s(20);
                round(
                    dc,
                    rect(
                        bounds.left + (width(bounds) - dot) / 2,
                        bounds.top + (height(bounds) - dot) / 2,
                        dot,
                        dot,
                    ),
                    dot,
                    rgb(self.ink),
                );
                return;
            }
            let dim = self.size().is_none()
                && matches!(button, Button::Smaller | Button::Larger | Button::Size);
            let foreground = if dim { 0x008c8c8c } else { 0x00f4f4f4 };
            if button == Button::Size {
                let mut area = bounds;
                let label = self.size().map_or("—".to_owned(), |size| size.to_string());
                let text: Vec<_> = label.encode_utf16().collect();
                SetTextColor(dc, foreground);
                DrawTextW(
                    dc,
                    text.as_ptr(),
                    text.len() as i32,
                    &mut area,
                    DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
                );
            } else {
                let size = self.s(20);
                let center = if button == Button::Shapes {
                    bounds.left + self.s(21)
                } else {
                    (bounds.left + bounds.right) / 2
                };
                let glyph = rect(
                    center - size / 2,
                    bounds.top + (height(bounds) - size) / 2,
                    size,
                    size,
                );
                draw_icon(dc, button, glyph, foreground);
                if button == Button::Shapes {
                    let x = bounds.right - self.s(8);
                    let y = (bounds.top + bounds.bottom) / 2;
                    let points = [
                        POINT {
                            x: x - self.s(3),
                            y: y - self.s(1),
                        },
                        POINT {
                            x,
                            y: y + self.s(2),
                        },
                        POINT {
                            x: x + self.s(3),
                            y: y - self.s(1),
                        },
                    ];
                    let pen = CreatePen(PS_SOLID, 1, foreground);
                    if !pen.is_null() {
                        let old = SelectObject(dc, pen);
                        Polyline(dc, points.as_ptr(), points.len() as i32);
                        SelectObject(dc, old);
                        DeleteObject(pen);
                    }
                }
            }
        }
    }
}

fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

fn inset(bounds: RECT, p: i32) -> RECT {
    rect(
        bounds.left + p,
        bounds.top + p,
        width(bounds) - p * 2,
        height(bounds) - p * 2,
    )
}

fn contains(r: RECT, p: POINT) -> bool {
    (r.left..r.right).contains(&p.x) && (r.top..r.bottom).contains(&p.y)
}

fn rgb([r, g, b]: Ink) -> COLORREF {
    u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16
}

unsafe fn round(dc: HDC, bounds: RECT, radius: i32, color: COLORREF) {
    unsafe {
        SetDCBrushColor(dc, color);
        RoundRect(
            dc,
            bounds.left,
            bounds.top,
            bounds.right,
            bounds.bottom,
            radius * 2,
            radius * 2,
        );
    }
}

unsafe fn draw_icon(dc: HDC, button: Button, bounds: RECT, color: COLORREF) {
    let x = |v| bounds.left + width(bounds) * v / 20;
    let y = |v| bounds.top + height(bounds) * v / 20;
    unsafe {
        let pen = CreatePen(PS_SOLID, (width(bounds) / 14).max(1), color);
        if pen.is_null() {
            return;
        }
        let old = SelectObject(dc, pen);
        let brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
        let line = |coords: &[(i32, i32)]| {
            let points: Vec<_> = coords
                .iter()
                .map(|&(a, b)| POINT { x: x(a), y: y(b) })
                .collect();
            Polyline(dc, points.as_ptr(), points.len() as i32);
        };
        match button {
            Button::Tool(Tool::Select) => {
                line(&[(4, 2), (17, 10), (11, 12), (8, 18), (4, 2)]);
            }
            Button::Tool(Tool::Draw) => {
                line(&[
                    (2, 15),
                    (8, 6),
                    (11, 4),
                    (13, 6),
                    (8, 15),
                    (10, 17),
                    (16, 9),
                    (18, 10),
                    (16, 15),
                    (18, 16),
                ]);
            }
            Button::Tool(Tool::Text) => {
                line(&[(4, 5), (4, 3), (16, 3), (16, 5)]);
                line(&[(10, 3), (10, 17)]);
                line(&[(7, 17), (13, 17)]);
            }
            Button::Shapes => {
                Ellipse(dc, x(2), y(2), x(14), y(14));
                RoundRect(dc, x(9), y(8), x(19), y(19), x(4) - x(0), y(4) - y(0));
            }
            Button::Tool(Tool::Erase) => {
                line(&[
                    (3, 14),
                    (12, 3),
                    (16, 3),
                    (19, 7),
                    (9, 18),
                    (7, 18),
                    (3, 14),
                ]);
                line(&[(7, 9), (14, 14)]);
            }
            Button::Smaller | Button::Larger => {
                line(&[(5, 10), (15, 10)]);
                if button == Button::Larger {
                    line(&[(10, 5), (10, 15)]);
                }
            }
            Button::Copy => {
                line(&[(14, 2), (5, 2), (3, 4), (3, 14)]);
                RoundRect(dc, x(7), y(6), x(18), y(19), x(3) - x(0), y(3) - y(0));
            }
            Button::Shape(Shape::Rectangle) => {
                Rectangle(dc, x(2), y(5), x(18), y(15));
            }
            Button::Shape(Shape::RoundedRectangle) => {
                RoundRect(dc, x(2), y(5), x(18), y(15), x(7) - x(0), y(7) - y(0));
            }
            Button::Shape(Shape::Oval) => {
                Ellipse(dc, x(2), y(5), x(18), y(15));
            }
            Button::Shape(Shape::Line) => {
                line(&[(3, 16), (17, 4)]);
            }
            Button::Shape(Shape::Arrow) => {
                line(&[(3, 16), (17, 4)]);
                line(&[(10, 4), (17, 4), (17, 11)]);
            }
            Button::Shape(Shape::Triangle) => {
                line(&[(10, 3), (18, 16), (2, 16), (10, 3)]);
            }
            Button::Shape(Shape::Diamond) => {
                line(&[(10, 2), (18, 10), (10, 18), (2, 10), (10, 2)]);
            }
            _ => {}
        }
        SelectObject(dc, brush);
        SelectObject(dc, old);
        DeleteObject(pen);
    }
}

fn paint_pix(canvas: &mut Pixmap, x: i32, y: i32, size: i32, [r, g, b, a]: [u8; 4]) {
    if let Some(bounds) = Rect::from_xywh(x as f32, y as f32, size as f32, size as f32) {
        let mut fill = Paint::default();
        fill.set_color_rgba8(r, g, b, a);
        canvas.fill_rect(bounds, &fill, Transform::identity(), None);
    }
}
