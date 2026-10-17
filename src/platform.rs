//! Windows launch integration. GUI startup never allocates a console.

#![cfg(windows)]

use std::{os::windows::process::CommandExt, path::Path, process::Command};
use windows_sys::Win32::{
    System::Console::{ATTACH_PARENT_PROCESS, AttachConsole},
    UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
};

/// Reuse the invoking terminal for advanced CLI commands, if one exists.
pub fn attach_console() {
    // SAFETY: ATTACH_PARENT_PROCESS is the documented sentinel. No pointer or
    // handle ownership is transferred. Failure is expected without a parent
    // console (or when already attached), and must not create a GUI console.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

/// Display a fatal launch error even when the executable has no console.
pub fn show_error(message: &str) {
    // Replace embedded NULs so the native API cannot truncate the diagnostic.
    let message: Vec<u16> = message
        .encode_utf16()
        .map(|unit| if unit == 0 { 0xfffd } else { unit })
        .chain(std::iter::once(0))
        .collect();
    let title: Vec<u16> = format!("{} — unable to start\0", crate::APP_NAME)
        .encode_utf16()
        .collect();

    // SAFETY: Both UTF-16 buffers are NUL-terminated and remain alive for this
    // synchronous call. A null owner is permitted for a startup dialog.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// Open the containing directory of a saved output file, not the file itself.
pub fn open_folder(path: &Path) -> Result<(), String> {
    let output = std::path::absolute(path)
        .map_err(|error| format!("Could not resolve output path: {error}"))?;
    let folder = output
        .parent()
        .ok_or_else(|| format!("Output path has no containing folder: {}", output.display()))?;

    // CREATE_NO_WINDOW: launching Explorer must not flash a console. Use an
    // OsStr argument directly; no shell expansion, string quoting, or PowerShell.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    Command::new("explorer.exe")
        .arg(folder.as_os_str())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|error| format!("Could not open output folder {}: {error}", folder.display()))?;
    Ok(())
}
