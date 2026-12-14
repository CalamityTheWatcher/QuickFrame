use crate::mask::Mode;
use std::ffi::OsString;
use std::path::PathBuf;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD, RegGetValueW, RegSetKeyValueW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, VK_F1, VK_NUMPAD0, VK_NUMPAD9, VK_SNAPSHOT,
};
use windows_sys::core::{PCWSTR, w};

const APP_SETTINGS: PCWSTR = w!("Software\\QuickFrame");
const MASK_MODE: PCWSTR = w!("MaskMode");

pub fn load_mask() -> Mode {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            APP_SETTINGS,
            MASK_MODE,
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut value as *mut u32).cast(),
            &mut size,
        )
    };
    if result != ERROR_SUCCESS {
        return Mode::default();
    }
    Mode::ALL.get(value as usize).copied().unwrap_or_default()
}

pub fn save_mask(mode: Mode) -> bool {
    let value = mode as u32;
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            APP_SETTINGS,
            MASK_MODE,
            REG_DWORD,
            (&value as *const u32).cast(),
            size_of::<u32>() as u32,
        ) == ERROR_SUCCESS
    }
}

pub struct Settings {
    pub once: bool,
    pub hotkey: Hotkey,
    pub also_print_screen: bool,
    pub trace: Option<PathBuf>,
}

impl Settings {
    pub fn read(args: impl IntoIterator<Item = OsString>) -> Result<Self, &'static str> {
        let mut settings = Self {
            once: false,
            hotkey: Hotkey::parse("Ctrl+Shift+F9")?,
            also_print_screen: false,
            trace: None,
        };
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--once") => settings.once = true,
                Some("--also-print-screen") => settings.also_print_screen = true,
                Some("--hotkey") => {
                    let key = args.next().ok_or("Supply a shortcut after --hotkey.")?;
                    settings.hotkey = Hotkey::parse(key.to_str().ok_or("Invalid shortcut.")?)?;
                }
                Some("--trace") => {
                    settings.trace =
                        Some(args.next().ok_or("Supply a file after --trace.")?.into());
                }
                _ => {
                    return Err(
                        "Usage: quickframe [--once] [--hotkey Ctrl+Shift+F9] [--also-print-screen] [--trace FILE]",
                    );
                }
            }
        }
        Ok(settings)
    }
}

pub struct Hotkey {
    pub label: String,
    pub modifiers: u32,
    pub key: u32,
}

impl Hotkey {
    pub fn parse(value: &str) -> Result<Self, &'static str> {
        let invalid = "Use a shortcut like Ctrl+Alt+S, Ctrl+Shift+F9, Numpad2, or PrintScreen.";
        let mut parts = value.split('+').map(str::trim);
        let key = parts.next_back().ok_or(invalid)?.to_ascii_uppercase();
        let mut modifiers = 0;
        for part in parts {
            let bit = match part.to_ascii_uppercase().as_str() {
                "CTRL" => MOD_CONTROL,
                "ALT" => MOD_ALT,
                "SHIFT" => MOD_SHIFT,
                _ => return Err(invalid),
            };
            if modifiers & bit != 0 {
                return Err(invalid);
            }
            modifiers |= bit;
        }
        let key = match key.as_bytes() {
            b"PRINTSCREEN" | b"PRTSC" | b"PRTSCN" => u32::from(VK_SNAPSHOT),
            [b'N', b'U', b'M', b'P', b'A', b'D', digit] if digit.is_ascii_digit() => {
                u32::from(VK_NUMPAD0) + u32::from(digit - b'0')
            }
            [key] if key.is_ascii_alphanumeric() => u32::from(*key),
            [b'F', ..] => {
                let number = key[1..].parse::<u32>().map_err(|_| invalid)?;
                if !(1..=24).contains(&number) || number == 12 {
                    return Err("Choose F1 through F24. Windows reserves F12.");
                }
                u32::from(VK_F1) + number - 1
            }
            _ => return Err(invalid),
        };
        let keypad_digit = (u32::from(VK_NUMPAD0)..=u32::from(VK_NUMPAD9)).contains(&key);
        if modifiers == 0 && key != u32::from(VK_SNAPSHOT) && !keypad_digit {
            return Err("Add Ctrl, Alt, or Shift to avoid intercepting normal typing.");
        }
        Ok(Self {
            label: value.trim().to_owned(),
            modifiers: modifiers | MOD_NOREPEAT,
            key,
        })
    }

    pub fn is_print_screen(&self) -> bool {
        self.key == u32::from(VK_SNAPSHOT) && self.modifiers == MOD_NOREPEAT
    }
}
