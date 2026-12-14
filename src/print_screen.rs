use crate::PRINT_SCREEN_HOTKEY_ID;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::sync_channel;
use std::thread::{Builder, JoinHandle};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_SNAPSHOT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

static WINDOW: AtomicUsize = AtomicUsize::new(0);
static HELD: AtomicBool = AtomicBool::new(false);

pub struct PrintScreenBinding {
    thread_id: u32,
    worker: Option<JoinHandle<()>>,
}

impl PrintScreenBinding {
    pub fn install(target: HWND) -> Option<Self> {
        let target = target as usize;
        let (ready, installed) = sync_channel(1);
        // Keep hook notifications responsive even while the editor is rendering or saving.
        let worker = Builder::new()
            .name("QuickFrame Print Screen".into())
            .spawn(move || unsafe {
                let mut message: MSG = std::mem::zeroed();
                PeekMessageW(&mut message, null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
                WINDOW.store(target, Relaxed);
                let hook = SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(print_screen),
                    GetModuleHandleW(null()),
                    0,
                );
                if hook.is_null() {
                    WINDOW.store(0, Relaxed);
                    return;
                }
                if ready.send(GetCurrentThreadId()).is_ok() {
                    while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {}
                }
                UnhookWindowsHookEx(hook);
                WINDOW.store(0, Relaxed);
                HELD.store(false, Relaxed);
            })
            .ok()?;
        let thread_id = installed.recv().ok()?;
        Some(Self {
            thread_id,
            worker: Some(worker),
        })
    }
}

impl Drop for PrintScreenBinding {
    fn drop(&mut self) {
        unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) };
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

unsafe extern "system" fn print_screen(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32
            && (*(data as *const KBDLLHOOKSTRUCT)).vkCode == u32::from(VK_SNAPSHOT)
        {
            match message as u32 {
                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    if HELD.load(Relaxed) {
                        return 1;
                    }
                    let modified = [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
                        .iter()
                        .any(|&key| GetAsyncKeyState(i32::from(key)) < 0);
                    let window = WINDOW.load(Relaxed) as HWND;
                    if !modified
                        && !window.is_null()
                        && PostMessageW(window, WM_HOTKEY, PRINT_SCREEN_HOTKEY_ID as usize, 0) != 0
                    {
                        HELD.store(true, Relaxed);
                        return 1;
                    }
                }
                WM_KEYUP | WM_SYSKEYUP if HELD.swap(false, Relaxed) => return 1,
                _ => {}
            }
        }
        CallNextHookEx(null_mut(), code, message, data)
    }
}
