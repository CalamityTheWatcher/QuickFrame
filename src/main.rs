#![windows_subsystem = "windows"]

mod collage;
mod command_bar;
mod markup;
mod markup_art;
mod mask;
mod overlay;
mod print_screen;
mod raster;
mod save;
mod settings;
mod sheet;

use collage::{Action, Collage, Handle};
use command_bar::{CommandBar, Control, OUTLINE_PADDING};
use markup::Editor;
use mask::{Drag, Mode, Shape};
use overlay::{Selection, padded};
use print_screen::PrintScreenBinding;
use raster::{ClipboardImage, ClipboardStatus, RgbaImage, height, width};
use settings::{Hotkey, Settings, load_mask, save_mask};
use std::ffi::OsString;
use std::fs::File;
use std::io::Write;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT,
    WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

const TRAY_EVENT: u32 = WM_APP + 1;
const CANCEL_EVENT: u32 = WM_APP + 2;
const CAPTURE_LOST: u32 = WM_APP + 3;
const FOCUS_LOST: u32 = WM_APP + 4;
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const HOTKEY_ID: i32 = 1;
const ESCAPE_HOTKEY_ID: i32 = 2;
const MARKUP_ENTER_HOTKEY_ID: i32 = 3;
const PRINT_SCREEN_HOTKEY_ID: i32 = 4;
const SHIFT_MOUSE_FLAG: usize = 0x0004;
const CLIPBOARD_TIMER: usize = 1;
const CAPTURE: usize = 1;
const EXIT: usize = 2;
const APP_NAME: *const u16 = w!("QuickFrame");

struct App {
    hwnd: HWND,
    cross_cursor: HCURSOR,
    arrow_cursor: HCURSOR,
    once: bool,
    done: bool,
    failure: Option<&'static str>,
    tray: Option<NOTIFYICONDATAW>,
    selection: Option<Selection>,
    editor: Option<Editor>,
    pending: Option<PendingClipboard>,
    trace: Option<File>,
}

struct PendingClipboard {
    image: ClipboardImage,
    requested: Instant,
    queued: Instant,
}

fn main() {
    let mut args = std::env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "--validate-hotkey") {
        args.next();
        let valid = args
            .next()
            .and_then(|value| value.into_string().ok())
            .is_some_and(|value| Hotkey::parse(&value).is_ok())
            && args.next().is_none();
        std::process::exit(i32::from(!valid));
    }
    if let Err(error) = run(args) {
        show_error(error);
        std::process::exit(1);
    }
}

fn run(args: impl IntoIterator<Item = OsString>) -> Result<(), &'static str> {
    let launch_started = Instant::now();
    let settings = Settings::read(args)?;
    let _tray_instance = if settings.once {
        None
    } else {
        let Some(instance) = TrayInstance::open()? else {
            return Ok(());
        };
        Some(instance)
    };
    let trace = settings
        .trace
        .as_ref()
        .map(File::create)
        .transpose()
        .map_err(|_| "Could not open the timing log.")?;

    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == 0 {
            return Err("Could not enable per-monitor DPI handling.");
        }
        let instance = GetModuleHandleW(null());
        let cursor = LoadCursorW(null_mut(), IDC_CROSS);
        let icon = LoadIconW(null_mut(), IDI_APPLICATION);
        let class = WNDCLASSW {
            hInstance: instance,
            lpfnWndProc: Some(window_proc),
            lpszClassName: w!("QuickFrame.Selection"),
            hCursor: cursor,
            hIcon: icon,
            ..std::mem::zeroed()
        };
        if RegisterClassW(&class) == 0 {
            return Err("Could not register the capture window.");
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.lpszClassName,
            APP_NAME,
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return Err("Could not create the capture window.");
        }
        let mut app = App {
            hwnd,
            cross_cursor: cursor,
            arrow_cursor: LoadCursorW(null_mut(), IDC_ARROW),
            once: settings.once,
            done: false,
            failure: None,
            tray: None,
            selection: None,
            editor: None,
            pending: None,
            trace,
        };
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        let mut _print_screen = None;
        if settings.once {
            app.start(launch_started);
        } else {
            let primary_print_screen = settings.hotkey.is_print_screen();
            if !primary_print_screen
                && RegisterHotKey(
                    hwnd,
                    HOTKEY_ID,
                    settings.hotkey.modifiers,
                    settings.hotkey.key,
                ) == 0
            {
                return Err(
                    "The shortcut is unavailable. Choose a different shortcut with --hotkey.",
                );
            }
            let mut hotkey_label = settings.hotkey.label.clone();
            if primary_print_screen || settings.also_print_screen {
                _print_screen = PrintScreenBinding::install(hwnd);
                if _print_screen.is_none() {
                    if primary_print_screen {
                        return Err("Could not bind Print Screen. Choose a different shortcut.");
                    }
                    show_owned_error(
                        hwnd,
                        "Could not bind Print Screen. Your custom shortcut is still available.",
                    );
                } else if !primary_print_screen {
                    hotkey_label.push_str(" / Print Screen");
                }
            }
            let mut tray = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 1,
                uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
                uCallbackMessage: TRAY_EVENT,
                hIcon: icon,
                ..std::mem::zeroed()
            };
            for (dst, src) in tray
                .szTip
                .iter_mut()
                .take(127)
                .zip(format!("QuickFrame · {hotkey_label}").encode_utf16())
            {
                *dst = src;
            }
            app.tray = Some(tray);
            if !app.add_tray_icon() {
                return Err("Could not add the QuickFrame tray icon.");
            }
            app.log("ready");
        }

        let mut message = MSG {
            ..std::mem::zeroed()
        };
        while !app.done {
            match GetMessageW(&mut message, null_mut(), 0, 0) {
                -1 => return Err("Windows stopped delivering capture window messages."),
                0 => break,
                _ => {}
            }
            if message.hwnd == hwnd && taskbar_created != 0 && message.message == taskbar_created {
                app.add_tray_icon();
                continue;
            }
            if let Some(editor) = &app.editor
                && (message.hwnd == hwnd || editor.text_window() == Some(message.hwnd))
                && message.message == WM_KEYDOWN
                && message.wParam == usize::from(VK_S)
                && GetKeyState(i32::from(VK_CONTROL)) < 0
                && GetKeyState(i32::from(VK_SHIFT)) >= 0
                && GetKeyState(i32::from(VK_MENU)) >= 0
            {
                if message.lParam & (1 << 30) == 0 {
                    app.save_markup();
                }
                continue;
            }
            if message.message == WM_KEYDOWN
                && app.editor.as_ref().and_then(Editor::text_window) == Some(message.hwnd)
                && (message.wParam == usize::from(VK_ESCAPE)
                    || (message.wParam == usize::from(VK_RETURN)
                        && GetKeyState(i32::from(VK_SHIFT)) >= 0))
            {
                app.finish_markup_text(message.wParam == usize::from(VK_RETURN));
                continue;
            }
            if message.hwnd != hwnd || !app.handle(&message) {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if let Some(error) = app.failure {
            return Err(error);
        }
    }
    Ok(())
}

impl App {
    fn add_tray_icon(&self) -> bool {
        let Some(mut tray) = self.tray else {
            return false;
        };
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &tray) == 0 {
                return false;
            }
            tray.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            Shell_NotifyIconW(NIM_SETVERSION, &tray);
        }
        true
    }

    fn handle(&mut self, message: &MSG) -> bool {
        if self.editor.is_some() {
            return self.handle_editor(message);
        }
        match message.message {
            WM_HOTKEY
                if message.wParam == HOTKEY_ID as usize
                    || message.wParam == PRINT_SCREEN_HOTKEY_ID as usize =>
            {
                self.start(event_time(message));
            }
            WM_HOTKEY if message.wParam == ESCAPE_HOTKEY_ID as usize => self.escape(),
            WM_PAINT => self.paint(),
            WM_LBUTTONDOWN => self.begin_drag(
                client_point(message.lParam),
                message.wParam & SHIFT_MOUSE_FLAG != 0,
            ),
            WM_MOUSEMOVE => self.move_drag(client_point(message.lParam)),
            WM_LBUTTONUP => self.finish_drag(client_point(message.lParam)),
            WM_KEYDOWN | WM_SYSKEYDOWN if message.wParam == usize::from(VK_ESCAPE) => self.escape(),
            WM_KEYDOWN if (0x31..=0x33).contains(&message.wParam) => {
                self.choose_mode(Mode::ALL[message.wParam - 0x31]);
            }
            WM_KEYDOWN if matches!(message.wParam as u16, VK_UP | VK_DOWN | VK_RETURN) => {
                self.dropdown_key(message.wParam as u16);
            }
            WM_RBUTTONUP | CANCEL_EVENT => self.cancel(),
            FOCUS_LOST => {
                if unsafe { GetForegroundWindow() } != self.hwnd {
                    self.cancel();
                }
            }
            CAPTURE_LOST => {
                if self.selection.as_ref().is_some_and(|selection| {
                    selection.is_adjusting() || selection.bar.pressed.is_some()
                }) && unsafe { GetCapture() } != self.hwnd
                {
                    self.cancel();
                }
            }
            WM_TIMER if message.wParam == CLIPBOARD_TIMER => self.publish_clipboard(),
            TRAY_EVENT => self.tray_event(message),
            _ => return false,
        }
        true
    }

    fn start(&mut self, started: Instant) {
        if self.selection.is_some() || self.editor.is_some() || self.pending.is_some() {
            return;
        }
        let (bounds, cursor) = unsafe {
            let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let mut cursor = POINT { x: 0, y: 0 };
            GetCursorPos(&mut cursor);
            (
                RECT {
                    left,
                    top,
                    right: left + GetSystemMetrics(SM_CXVIRTUALSCREEN),
                    bottom: top + GetSystemMetrics(SM_CYVIRTUALSCREEN),
                },
                cursor,
            )
        };
        let bar = unsafe {
            let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
            if MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST) != monitor {
                // Query the window's actual per-monitor DPI while it is still hidden.
                SetWindowPos(
                    self.hwnd,
                    null_mut(),
                    cursor.x,
                    cursor.y,
                    1,
                    1,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
            CommandBar::new(bounds, monitor, GetDpiForWindow(self.hwnd), load_mask())
        };
        match Selection::new(bounds, bar, started) {
            Ok(selection) => self.selection = Some(selection),
            Err(error) => {
                self.fail(error);
                return;
            }
        }
        unsafe {
            // Register Esc before showing the overlay, even when another app keeps focus.
            RegisterHotKey(
                self.hwnd,
                ESCAPE_HOTKEY_ID,
                MOD_NOREPEAT,
                u32::from(VK_ESCAPE),
            );
            if SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                bounds.left,
                bounds.top,
                width(bounds),
                height(bounds),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            ) == 0
            {
                UnregisterHotKey(self.hwnd, ESCAPE_HOTKEY_ID);
                self.selection = None;
                self.fail("Could not position the capture window.");
                return;
            }
            SetForegroundWindow(self.hwnd);
            InvalidateRect(self.hwnd, null(), 0);
        }
        self.move_drag(POINT {
            x: cursor.x - bounds.left,
            y: cursor.y - bounds.top,
        });
    }

    fn paint(&mut self) {
        unsafe {
            let mut ps = PAINTSTRUCT {
                ..std::mem::zeroed()
            };
            let dc = BeginPaint(self.hwnd, &mut ps);
            if let Some(selection) = &mut self.selection {
                selection.paint(dc, ps.rcPaint);
            } else if let Some(editor) = &mut self.editor {
                editor.paint(dc, ps.rcPaint);
            }
            EndPaint(self.hwnd, &ps);
        }
        if let Some(selection) = &mut self.selection
            && !selection.painted
        {
            selection.painted = true;
            let elapsed = selection.started.elapsed();
            self.log_time("overlay_painted", elapsed);
        }
    }

    fn begin_drag(&mut self, point: POINT, force_new: bool) {
        if let Some(selection) = &mut self.selection
            && !selection.is_adjusting()
        {
            let pressed = selection.bar.hit(point);
            if selection.bar.menu_open && pressed.is_none() {
                selection.bar.show_menu(false);
                unsafe { InvalidateRect(self.hwnd, &selection.bar.paint_bounds(), 0) };
                return;
            }
            selection.bar.pressed = pressed;
            selection.bar.update_hover(point);
            if selection.bar.pressed.is_none() {
                let mut point = point;
                let mut edit = None;
                let clip = selection.client_bounds();
                if let Some(collage) = &mut selection.collage {
                    point = clamp_point(point, clip);
                    let old_selection = collage.selected_bounds();
                    if !force_new {
                        edit = collage.begin_edit(point, selection.bar.handle_hit_radius());
                    }
                    invalidate_tiles(
                        self.hwnd,
                        &selection.bar,
                        old_selection.into_iter().chain(collage.selected_bounds()),
                    );
                }
                if let Some(action) = edit {
                    unsafe { SetCursor(edit_cursor(action)) };
                } else {
                    selection.drag = Some(Drag::new(selection.bar.mode, point));
                    unsafe { SetCursor(self.cross_cursor) };
                }
            }
            unsafe {
                SetCapture(self.hwnd);
                InvalidateRect(self.hwnd, &selection.bar.paint_bounds(), 0);
            }
        }
    }

    fn move_drag(&mut self, point: POINT) {
        let Some(selection) = &mut self.selection else {
            return;
        };
        let clip = selection.client_bounds();
        if let Some(collage) = &mut selection.collage
            && collage.editing().is_some()
        {
            if let Some((old, new)) = collage.update_edit(point, clip) {
                invalidate_tiles(self.hwnd, &selection.bar, [old, new]);
            }
            return;
        }
        let Some(drag) = &mut selection.drag else {
            let cursor = if selection.bar.hit(point).is_some() {
                self.arrow_cursor
            } else if let Some(action) = selection
                .collage
                .as_ref()
                .and_then(|collage| collage.hover(point, selection.bar.handle_hit_radius()))
            {
                edit_cursor(action)
            } else {
                self.cross_cursor
            };
            unsafe { SetCursor(cursor) };
            if selection.bar.update_hover(point) {
                unsafe { InvalidateRect(self.hwnd, &selection.bar.paint_bounds(), 0) };
            }
            return;
        };
        let point = if selection.collage.is_some() {
            clamp_point(point, clip)
        } else {
            point
        };
        let old = drag.shape().bounds();
        if drag.update(point) {
            for bounds in [old, drag.shape().bounds()] {
                unsafe { InvalidateRect(self.hwnd, &padded(bounds, OUTLINE_PADDING), 0) };
            }
        }
    }

    fn choose_mode(&mut self, mode: Mode) {
        if let Some(selection) = &mut self.selection
            && !selection.is_adjusting()
        {
            selection.bar.show_menu(false);
            unsafe { InvalidateRect(self.hwnd, &selection.bar.paint_bounds(), 0) };
            if selection.bar.mode != mode && !save_mask(mode) {
                show_error("Could not save the mask preference.");
                return;
            }
            selection.bar.mode = mode;
        }
    }

    fn dropdown_key(&mut self, key: u16) {
        if let Some(selection) = &mut self.selection
            && !selection.is_adjusting()
        {
            match key {
                VK_RETURN if selection.bar.menu_open => {
                    let mode = selection.bar.focused_mode();
                    self.choose_mode(mode);
                    return;
                }
                VK_RETURN if selection.collage.is_some() => {
                    self.finish_collage();
                    return;
                }
                VK_RETURN => selection.bar.show_menu(true),
                VK_UP => selection.bar.focus_item(-1),
                VK_DOWN => selection.bar.focus_item(1),
                _ => return,
            }
            unsafe { InvalidateRect(self.hwnd, &selection.bar.paint_bounds(), 0) };
        }
    }

    fn finish_drag(&mut self, point: POINT) {
        let Some(selection) = &mut self.selection else {
            return;
        };
        if let Some(control) = selection.bar.pressed.take() {
            let hit = selection.bar.hit(point);
            selection.bar.update_hover(point);
            unsafe {
                ReleaseCapture();
                InvalidateRect(self.hwnd, &selection.bar.paint_bounds(), 0);
            }
            if hit == Some(control) {
                match control {
                    Control::Dropdown => selection.bar.show_menu(!selection.bar.menu_open),
                    Control::Collage => self.collage_action(),
                    Control::Mask(mode) => self.choose_mode(mode),
                }
            }
            return;
        }
        let clip = selection.client_bounds();
        if let Some(collage) = &mut selection.collage
            && collage.editing().is_some()
        {
            if let Some((old, new)) = collage.update_edit(point, clip) {
                invalidate_tiles(self.hwnd, &selection.bar, [old, new]);
            }
            collage.finish_edit();
            unsafe {
                ReleaseCapture();
                InvalidateRect(self.hwnd, &selection.bar.paint_bounds(), 0);
            }
            return;
        }
        let Some(drag) = &mut selection.drag else {
            return;
        };
        let previous = drag.shape().bounds();
        let point = if selection.collage.is_some() {
            clamp_point(point, clip)
        } else {
            point
        };
        drag.update(point);
        if !drag.shape().has_pixels(clip) {
            selection.drag = None;
            unsafe {
                ReleaseCapture();
                InvalidateRect(self.hwnd, null(), 0);
            }
            return;
        }
        if let Some(collage) = &mut selection.collage {
            let tile = selection.drag.take().expect("active selection has a drag");
            let bounds = tile.shape().bounds();
            let old_selection = collage.selected_bounds();
            collage.add(tile);
            invalidate_tiles(
                self.hwnd,
                &selection.bar,
                [previous, bounds].into_iter().chain(old_selection),
            );
            unsafe {
                ReleaseCapture();
                InvalidateRect(self.hwnd, &selection.bar.paint_bounds(), 0);
            }
            return;
        }

        let shape = selection
            .drag
            .as_ref()
            .expect("active selection has a drag")
            .shape();
        let opaque = matches!(shape, Shape::Rectangle(_));
        let bounds = selection.bounds;
        match selection.original.capture_image(shape, clip) {
            Ok(image) => self.open_markup(image, opaque, bounds),
            Err(error) => {
                self.hide();
                self.fail(error);
            }
        }
    }

    fn collage_action(&mut self) {
        let Some(selection) = &mut self.selection else {
            return;
        };
        if selection
            .collage
            .as_ref()
            .is_some_and(|collage| !collage.tiles().is_empty())
        {
            self.finish_collage();
        } else {
            selection.collage = selection.collage.is_none().then(Collage::default);
            selection.bar.show_menu(false);
            unsafe { InvalidateRect(self.hwnd, &selection.bar.paint_bounds(), 0) };
        }
    }

    fn finish_collage(&mut self) {
        let Some(selection) = &self.selection else {
            return;
        };
        let Some(tiles) = selection
            .collage
            .as_ref()
            .map(Collage::tiles)
            .filter(|tiles| !tiles.is_empty())
        else {
            return;
        };
        let bounds = selection.bounds;
        match selection
            .original
            .capture_collage(tiles, selection.client_bounds())
        {
            Ok(image) => self.open_markup(image, false, bounds),
            Err(error) => show_error(error),
        }
    }

    fn open_markup(&mut self, image: RgbaImage, opaque: bool, bounds: RECT) {
        let (work, dpi) = unsafe {
            let mut pointer = POINT {
                x: bounds.left,
                y: bounds.top,
            };
            GetCursorPos(&mut pointer);
            let monitor = MonitorFromPoint(pointer, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..std::mem::zeroed()
            };
            let work = if GetMonitorInfoW(monitor, &mut info) != 0 {
                info.rcWork
            } else {
                bounds
            };
            (
                RECT {
                    left: work.left - bounds.left,
                    top: work.top - bounds.top,
                    right: work.right - bounds.left,
                    bottom: work.bottom - bounds.top,
                },
                GetDpiForWindow(self.hwnd),
            )
        };
        let editor = Editor::new(image, opaque, work, dpi).and_then(|editor| {
            editor.apply_window_region(self.hwnd)?;
            Ok(editor)
        });
        match editor {
            Ok(editor) => {
                self.selection = None;
                self.editor = Some(editor);
                self.register_markup_enter();
                unsafe {
                    if GetCapture() == self.hwnd {
                        ReleaseCapture();
                    }
                    SetCursor(self.arrow_cursor);
                    InvalidateRect(self.hwnd, null(), 0);
                }
                self.log("markup_ready");
            }
            Err(error) => {
                self.hide();
                self.fail(error);
            }
        }
    }

    fn handle_editor(&mut self, message: &MSG) -> bool {
        let point = client_point(message.lParam);
        match message.message {
            WM_PAINT => self.paint(),
            WM_LBUTTONDOWN => {
                let editor = self.editor.as_mut().unwrap();
                if !editor.dragging() {
                    let cursor = editor.pointer(point).map(edit_cursor).unwrap_or_else(|| {
                        if editor.over_controls(point) || !editor.over_canvas(point) {
                            self.arrow_cursor
                        } else {
                            self.cross_cursor
                        }
                    });
                    match editor.down(self.hwnd, point) {
                        Ok(true) => self.copy_markup(event_time(message)),
                        Ok(false) => {
                            if editor.dragging() {
                                unsafe {
                                    SetCursor(cursor);
                                    SetCapture(self.hwnd);
                                }
                            }
                        }
                        Err(error) => show_error(error),
                    }
                }
                unsafe { InvalidateRect(self.hwnd, null(), 0) };
            }
            WM_MOUSEMOVE => {
                let editor = self.editor.as_mut().unwrap();
                let changed = editor.moved(point);
                unsafe {
                    if editor.dragging() {
                        if changed {
                            InvalidateRect(self.hwnd, &editor.canvas(), 0);
                        }
                    } else {
                        let controls = editor.over_controls(point);
                        if controls {
                            TrackMouseEvent(&mut TRACKMOUSEEVENT {
                                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                                dwFlags: TME_LEAVE,
                                hwndTrack: self.hwnd,
                                dwHoverTime: 0,
                            });
                        }
                        let cursor = if let Some(action) = editor.pointer(point) {
                            edit_cursor(action)
                        } else if controls || !editor.over_canvas(point) {
                            self.arrow_cursor
                        } else {
                            self.cross_cursor
                        };
                        SetCursor(cursor);
                        if changed {
                            InvalidateRect(self.hwnd, null(), 0);
                        }
                    }
                }
            }
            WM_MOUSELEAVE => {
                if self.editor.as_mut().unwrap().clear_hover() {
                    unsafe { InvalidateRect(self.hwnd, null(), 0) };
                }
            }
            WM_LBUTTONUP => {
                self.editor.as_mut().unwrap().up(point);
                unsafe {
                    if GetCapture() == self.hwnd {
                        ReleaseCapture();
                    }
                    InvalidateRect(self.hwnd, null(), 0);
                }
            }
            WM_HOTKEY if message.wParam == ESCAPE_HOTKEY_ID as usize => self.escape_markup(),
            WM_HOTKEY if message.wParam == MARKUP_ENTER_HOTKEY_ID as usize => {
                self.enter_markup(event_time(message));
            }
            WM_HOTKEY => {}
            WM_KEYDOWN | WM_SYSKEYDOWN if message.wParam == usize::from(VK_ESCAPE) => {
                self.escape_markup()
            }
            WM_KEYDOWN if message.wParam == usize::from(VK_RETURN) => {
                self.enter_markup(event_time(message));
            }
            WM_KEYDOWN
                if message.wParam == usize::from(VK_Z)
                    && unsafe { GetKeyState(i32::from(VK_CONTROL)) } < 0
                    && unsafe { GetKeyState(i32::from(VK_MENU)) } >= 0 =>
            {
                let editor = self.editor.as_mut().unwrap();
                let redo = unsafe { GetKeyState(i32::from(VK_SHIFT)) } < 0;
                if editor.step_history(redo) {
                    unsafe { InvalidateRect(self.hwnd, &editor.canvas(), 0) };
                }
            }
            WM_KEYDOWN
                if matches!(
                    message.wParam as u16,
                    VK_DELETE | VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN
                ) =>
            {
                let editor = self.editor.as_mut().unwrap();
                match message.wParam as u16 {
                    VK_DELETE => editor.remove_selection(),
                    VK_LEFT => editor.nudge(-1, 0),
                    VK_RIGHT => editor.nudge(1, 0),
                    VK_UP => editor.nudge(0, -1),
                    VK_DOWN => editor.nudge(0, 1),
                    _ => {}
                }
                unsafe { InvalidateRect(self.hwnd, &editor.canvas(), 0) };
            }
            WM_RBUTTONUP => self.cancel_markup(),
            CANCEL_EVENT if message.wParam as u32 == WM_DISPLAYCHANGE => self.cancel_markup(),
            FOCUS_LOST => {
                if unsafe { GetForegroundWindow() } != self.hwnd
                    && self.editor.as_mut().unwrap().cancel_menu()
                {
                    self.refresh_markup_region();
                }
            }
            CAPTURE_LOST | CANCEL_EVENT => {
                if unsafe { GetCapture() } != self.hwnd {
                    self.editor.as_mut().unwrap().discard_gesture();
                    unsafe { InvalidateRect(self.hwnd, null(), 0) };
                }
            }
            _ => return false,
        }
        true
    }

    fn enter_markup(&mut self, requested: Instant) {
        if self.editor.as_ref().and_then(Editor::text_window).is_some() {
            self.finish_markup_text(true);
        } else {
            self.copy_markup(requested);
        }
    }

    fn register_markup_enter(&mut self) {
        if unsafe {
            RegisterHotKey(
                self.hwnd,
                MARKUP_ENTER_HOTKEY_ID,
                MOD_NOREPEAT,
                u32::from(VK_RETURN),
            )
        } == 0
        {
            self.log("markup_enter_hotkey_unavailable");
        }
    }

    fn save_markup(&mut self) {
        let Some(editor) = self.editor.as_mut().filter(|editor| !editor.dragging()) else {
            return;
        };
        unsafe {
            // Let the modal dialog receive Enter and Esc directly.
            UnregisterHotKey(self.hwnd, ESCAPE_HOTKEY_ID);
            UnregisterHotKey(self.hwnd, MARKUP_ENTER_HOTKEY_ID);
        }
        match save::choose_path(self.hwnd).and_then(|path| {
            let Some(path) = path else { return Ok(false) };
            editor.finish_text(self.hwnd, true)?;
            editor.save(&path)?;
            Ok(true)
        }) {
            Ok(true) => self.log("image_saved"),
            Ok(false) => {}
            Err(error) => show_owned_error(self.hwnd, error),
        }
        unsafe {
            RegisterHotKey(
                self.hwnd,
                ESCAPE_HOTKEY_ID,
                MOD_NOREPEAT,
                u32::from(VK_ESCAPE),
            );
            if let Some(text) = self.editor.as_ref().and_then(Editor::text_window) {
                SetFocus(text);
            }
        }
        self.register_markup_enter();
        self.refresh_markup_region();
    }

    fn finish_markup_text(&mut self, apply: bool) {
        if let Some(editor) = &mut self.editor {
            if let Err(error) = editor.finish_text(self.hwnd, apply) {
                show_error(error);
            }
            self.refresh_markup_region();
        }
    }

    fn refresh_markup_region(&self) {
        if let Some(editor) = &self.editor {
            if let Err(error) = editor.apply_window_region(self.hwnd) {
                show_error(error);
            }
            unsafe { InvalidateRect(self.hwnd, null(), 0) };
        }
    }

    fn copy_markup(&mut self, requested: Instant) {
        let Some(editor) = &self.editor else { return };
        if editor.dragging() {
            return;
        }
        match editor.copy() {
            Ok(image) => {
                self.editor = None;
                self.close_overlay();
                self.queue_clipboard(image, requested);
            }
            Err(error) => show_error(error),
        }
    }

    fn escape_markup(&mut self) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        if editor.text_window().is_some() {
            self.finish_markup_text(false);
        } else if editor.cancel_menu() {
            self.refresh_markup_region();
        } else {
            self.cancel_markup();
        }
    }

    fn cancel_markup(&mut self) {
        self.editor = None;
        self.close_overlay();
        self.log("cancelled");
        self.done = self.once;
    }

    fn queue_clipboard(&mut self, image: ClipboardImage, requested: Instant) {
        self.pending = Some(PendingClipboard {
            image,
            requested,
            queued: Instant::now(),
        });
        self.publish_clipboard();
    }

    fn publish_clipboard(&mut self) {
        let Some(pending) = &mut self.pending else {
            return;
        };
        let result = pending.image.publish(self.hwnd);
        let elapsed = pending.requested.elapsed();
        if matches!(result, ClipboardStatus::Busy)
            && pending.queued.elapsed() < Duration::from_millis(400)
            && unsafe { SetTimer(self.hwnd, CLIPBOARD_TIMER, 15, None) } != 0
        {
            return;
        }
        unsafe { KillTimer(self.hwnd, CLIPBOARD_TIMER) };
        self.pending = None;
        if matches!(result, ClipboardStatus::Copied) {
            self.log_time("clipboard_ready", elapsed);
            self.done = self.once;
        } else {
            self.fail("Could not copy the screenshot. Try again when the clipboard is available.");
        }
    }

    fn hide(&mut self) -> Option<Selection> {
        let selection = self.selection.take()?;
        self.close_overlay();
        Some(selection)
    }

    fn close_overlay(&self) {
        unsafe {
            UnregisterHotKey(self.hwnd, ESCAPE_HOTKEY_ID);
            UnregisterHotKey(self.hwnd, MARKUP_ENTER_HOTKEY_ID);
            if GetCapture() == self.hwnd {
                ReleaseCapture();
            }
            ShowWindow(self.hwnd, SW_HIDE);
            SetWindowRgn(self.hwnd, null_mut(), 0);
        }
    }

    fn cancel(&mut self) {
        if self.hide().is_some() {
            self.log("cancelled");
            self.done = self.once;
        }
    }

    fn escape(&mut self) {
        if let Some(selection) = &mut self.selection
            && selection.bar.menu_open
        {
            selection.bar.show_menu(false);
            unsafe { InvalidateRect(self.hwnd, &selection.bar.paint_bounds(), 0) };
        } else {
            self.cancel();
        }
    }

    fn tray_event(&mut self, message: &MSG) {
        let event = (message.lParam & 0xffff) as u32;
        match event {
            NIN_SELECT | NIN_KEYSELECT => self.start(event_time(message)),
            WM_CONTEXTMENU => {
                let point = client_point(message.wParam as LPARAM);
                unsafe {
                    let menu = CreatePopupMenu();
                    if menu.is_null() {
                        return;
                    }
                    AppendMenuW(menu, MF_STRING, CAPTURE, w!("Capture region"));
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                    AppendMenuW(menu, MF_STRING, EXIT, w!("Exit"));
                    SetForegroundWindow(self.hwnd);
                    let command = TrackPopupMenu(
                        menu,
                        TPM_NONOTIFY | TPM_RETURNCMD | TPM_RIGHTBUTTON,
                        point.x,
                        point.y,
                        0,
                        self.hwnd,
                        null(),
                    ) as usize;
                    DestroyMenu(menu);
                    PostMessageW(self.hwnd, WM_NULL, 0, 0);
                    match command {
                        CAPTURE => self.start(Instant::now()),
                        EXIT => self.done = true,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn log(&mut self, entry: &str) {
        if let Some(trace) = &mut self.trace {
            let _ = writeln!(trace, "{entry}");
        }
    }

    fn log_time(&mut self, event: &str, elapsed: Duration) {
        if self.trace.is_some() {
            self.log(&format!("{event} {:.3} ms", elapsed.as_secs_f64() * 1000.0));
        }
    }

    fn fail(&mut self, error: &'static str) {
        self.log(error);
        if self.once {
            self.failure = Some(error);
            self.done = true;
        } else {
            show_error(error);
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if self.editor.take().is_some() {
            self.close_overlay();
        }
        self.hide();
        unsafe {
            if let Some(tray) = &self.tray {
                Shell_NotifyIconW(NIM_DELETE, tray);
            }
            if !self.once {
                UnregisterHotKey(self.hwnd, HOTKEY_ID);
            }
            DestroyWindow(self.hwnd);
        }
    }
}

struct TrayInstance(HANDLE);

impl TrayInstance {
    fn open() -> Result<Option<Self>, &'static str> {
        let handle = unsafe { CreateMutexW(null(), 0, w!("Local\\QuickFrame.Tray")) };
        if handle.is_null() {
            return Err("Could not start the QuickFrame tray app.");
        }
        let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let instance = Self(handle);
        Ok((!already_running).then_some(instance))
    }
}

impl Drop for TrayInstance {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn event_time(message: &MSG) -> Instant {
    // Message timestamps and GetTickCount share the same wrapping clock.
    let age = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount() }
        .wrapping_sub(message.time);
    let now = Instant::now();
    now.checked_sub(Duration::from_millis(u64::from(age)))
        .unwrap_or(now)
}

fn invalidate_tiles(hwnd: HWND, bar: &CommandBar, areas: impl IntoIterator<Item = RECT>) {
    for bounds in areas {
        unsafe { InvalidateRect(hwnd, &padded(bounds, bar.handle_hit_radius()), 0) };
    }
}

fn edit_cursor(action: Action) -> HCURSOR {
    let icon = match action {
        Action::Move => IDC_SIZEALL,
        Action::Resize(Handle::Top | Handle::Bottom) => IDC_SIZENS,
        Action::Resize(Handle::Left | Handle::Right) => IDC_SIZEWE,
        Action::Resize(Handle::TopLeft | Handle::BottomRight) => IDC_SIZENWSE,
        Action::Resize(Handle::TopRight | Handle::BottomLeft) => IDC_SIZENESW,
    };
    unsafe { LoadCursorW(null_mut(), icon) }
}

fn clamp_point(point: POINT, bounds: RECT) -> POINT {
    POINT {
        x: point.x.clamp(bounds.left, bounds.right),
        y: point.y.clamp(bounds.top, bounds.bottom),
    }
}

fn client_point(position: LPARAM) -> POINT {
    POINT {
        x: i32::from(position as i16),
        y: i32::from((position >> 16) as i16),
    }
}

fn show_error(error: &str) {
    show_owned_error(null_mut(), error);
}

fn show_owned_error(owner: HWND, error: &str) {
    let error: Vec<u16> = error.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(owner, error.as_ptr(), APP_NAME, MB_OK | MB_ICONERROR);
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ERASEBKGND => 1,
            WM_SETCURSOR if l as u16 == HTCLIENT as u16 => 1,
            WM_CANCELMODE | WM_DISPLAYCHANGE => {
                PostMessageW(hwnd, CANCEL_EVENT, msg as usize, 0);
                DefWindowProcW(hwnd, msg, w, l)
            }
            WM_CAPTURECHANGED => {
                PostMessageW(hwnd, CAPTURE_LOST, 0, 0);
                0
            }
            WM_KILLFOCUS => {
                PostMessageW(hwnd, FOCUS_LOST, 0, 0);
                DefWindowProcW(hwnd, msg, w, l)
            }
            WM_CLOSE => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, w, l),
        }
    }
}
