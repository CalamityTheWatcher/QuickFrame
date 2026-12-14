use crate::raster::RgbaImage;
use std::ffi::OsString;
use std::fs::{OpenOptions, remove_file, rename};
use std::io::{BufWriter, ErrorKind, Write};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::core::w;

pub fn choose_path(owner: HWND) -> Result<Option<PathBuf>, &'static str> {
    let mut name = vec![0u16; 32_768];
    for (out, unit) in name.iter_mut().zip("QuickFrame.png".encode_utf16()) {
        *out = unit;
    }
    let mut options = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: w!("PNG image (*.png)\0*.png\0"),
        nFilterIndex: 1,
        lpstrFile: name.as_mut_ptr(),
        nMaxFile: name.len() as u32,
        lpstrTitle: w!("Save image"),
        Flags: OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        lpstrDefExt: w!("png"),
        ..unsafe { std::mem::zeroed() }
    };
    if unsafe { GetSaveFileNameW(&mut options) } == 0 {
        return if unsafe { CommDlgExtendedError() } == 0 {
            Ok(None)
        } else {
            Err("Could not open the Save As dialog.")
        };
    }
    let end = name
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(name.len());
    let path = PathBuf::from(OsString::from_wide(&name[..end]));
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
    {
        return Err("Choose a filename ending in .png.");
    }
    Ok(Some(path))
}

pub fn write_png(path: &Path, image: &RgbaImage) -> Result<(), &'static str> {
    const ERROR: &str = "Could not save the PNG to that location.";
    let folder = path.parent().ok_or(ERROR)?;
    for suffix in 0..100 {
        // Stage the file in the destination directory so a failed write preserves any existing image.
        let temporary = folder.join(format!(".quickframe-{}-{suffix}.tmp", std::process::id()));
        let file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(ERROR),
        };
        let mut output = BufWriter::new(file);
        let encoded = image.write_png(&mut output).is_ok() && output.flush().is_ok();
        drop(output);
        if encoded && rename(&temporary, path).is_ok() {
            return Ok(());
        }
        let _ = remove_file(&temporary);
        return Err(ERROR);
    }
    Err(ERROR)
}
