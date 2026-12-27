//! Windows launch integration. GUI startup never allocates a console.

#![cfg(windows)]

use std::{ffi::OsStr, io, os::windows::process::CommandExt, path::Path, process::Command};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
    System::Console::{ATTACH_PARENT_PROCESS, AttachConsole},
    System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    },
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

    explorer(folder.as_os_str())
        .map_err(|error| format!("Could not open output folder {}: {error}", folder.display()))
}

/// Open a web page in the default browser. Explorer hands the address to the
/// desktop's browser, so the page does not inherit this app's elevation.
pub fn open_url(url: &str) -> Result<(), String> {
    explorer(OsStr::new(url)).map_err(|error| format!("Could not open {url}: {error}"))
}

/// Hand `target` to Explorer as one argument; no shell expansion, string
/// quoting, or PowerShell.
fn explorer(target: &OsStr) -> io::Result<()> {
    // Launching Explorer must not flash a console.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    Command::new("explorer.exe")
        .arg(target)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(drop)
}

/// Whether a process started from an executable named `exe` (such as
/// `ZenlessZoneZero.exe`, compared without regard to ASCII case) is running.
/// Only names are read, so this works for elevated and protected processes
/// alike.
pub fn process_running(exe: &str) -> io::Result<bool> {
    // SAFETY: Plain value arguments; the returned handle is checked below and
    // closed before returning.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: PROCESSENTRY32W is plain data, for which all zeroes is valid.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = u32::try_from(size_of::<PROCESSENTRY32W>()).expect("entry size fits in u32");
    // SAFETY: `snapshot` is a live process snapshot and `entry` is a writable
    // PROCESSENTRY32W with `dwSize` set, as both calls require.
    let mut more = unsafe { Process32FirstW(snapshot, &raw mut entry) } != 0;
    let result = loop {
        if !more {
            let error = io::Error::last_os_error();
            break if error.raw_os_error().map(i32::cast_unsigned) == Some(ERROR_NO_MORE_FILES) {
                Ok(false)
            } else {
                Err(error)
            };
        }
        let name = &entry.szExeFile;
        let len = name
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(name.len());
        if String::from_utf16_lossy(&name[..len]).eq_ignore_ascii_case(exe) {
            break Ok(true);
        }
        // SAFETY: As for Process32FirstW above.
        more = unsafe { Process32NextW(snapshot, &raw mut entry) } != 0;
    };
    // SAFETY: `snapshot` is a valid handle owned here and closed exactly once.
    unsafe {
        CloseHandle(snapshot);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_this_process_by_executable_name_in_any_case() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_str().unwrap();
        assert!(process_running(name).unwrap());
        assert!(process_running(&name.to_uppercase()).unwrap());
        assert!(!process_running("zzz-fetcher-no-such-process.exe").unwrap());
    }
}
