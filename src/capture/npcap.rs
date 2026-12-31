//! Optional second copy of incoming game traffic. PktMon can miss packets
//! acknowledged by the game even when its native loss counters stay at zero.
//! Use an installed Npcap only, with no link-time or installation requirement.
//!
//! Outgoing packets are read only to learn which servers the game writes to.
//! Decoding them could acknowledge a packet that PktMon has yet to deliver.
use super::filter::Packet;
use crate::frame::{self, FrameKind};
use libloading::os::windows::{
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
};
use std::collections::VecDeque;
use std::ffi::{CString, OsString, c_char, c_int, c_void};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr;
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

// Windows wpcap ABI, https://npcap.com/guide/wpcap/
type Handle = *mut c_void;
#[repr(C)]
struct Device {
    next: *mut Device,
    name: *const c_char,
    description: *const c_char,
    addresses: *mut c_void,
    flags: u32,
}
#[repr(C)]
struct Program {
    len: u32,
    instructions: *mut c_void,
}
#[repr(C)]
struct Header {
    // Windows timeval uses two 32-bit longs, even on x64.
    seconds: i32,
    micros: i32,
    captured: u32,
    original: u32,
}

type Open = unsafe extern "C" fn(*const c_char, c_int, c_int, c_int, *mut c_char) -> Handle;
type Compile = unsafe extern "C" fn(Handle, *mut Program, *const c_char, c_int, u32) -> c_int;
type Next = unsafe extern "C" fn(Handle, *mut *const Header, *mut *const u8) -> c_int;
type Close = unsafe extern "C" fn(Handle);

pub(super) struct Supplement {
    handles: VecDeque<Handle>,
    next: Next,
    close: Close,
    _library: Library,
}

fn library() -> Option<Library> {
    let mut path = [0u16; 260];
    // SAFETY: path has room for 260 UTF-16 code units.
    let len = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), 260) } as usize;
    if len == 0 || len >= path.len() {
        return None;
    }
    let path = PathBuf::from(OsString::from_wide(&path[..len])).join(r"Npcap\wpcap.dll");
    // SAFETY: the elevated app must never load wpcap or its dependencies
    // from the working directory, PATH, or a user-supplied location.
    unsafe {
        Library::load_with_flags(
            path,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
        .ok()
    }
}

impl Supplement {
    pub(super) fn open() -> Option<Self> {
        let lib = library()?;
        let filter = CString::new(format!("udp port {}", frame::GAME_PORT)).ok()?;
        let mut error = [0 as c_char; 256];
        let mut devices = ptr::null_mut();
        let mut handles = VecDeque::new();

        // SAFETY: signatures match the Npcap C API. Resolve all symbols before
        // allocating native resources. Device names live until freealldevs,
        // setfilter copies the compiled program, and each open handle is
        // closed here or transferred to Self, which keeps the DLL loaded.
        unsafe {
            let find = lib
                .get::<unsafe extern "C" fn(*mut *mut Device, *mut c_char) -> c_int>(
                    b"pcap_findalldevs",
                )
                .ok()?;
            let free = lib
                .get::<unsafe extern "C" fn(*mut Device)>(b"pcap_freealldevs")
                .ok()?;
            let open = lib.get::<Open>(b"pcap_open_live").ok()?;
            let datalink = lib
                .get::<unsafe extern "C" fn(Handle) -> c_int>(b"pcap_datalink")
                .ok()?;
            let compile = lib.get::<Compile>(b"pcap_compile").ok()?;
            let set_filter = lib
                .get::<unsafe extern "C" fn(Handle, *mut Program) -> c_int>(b"pcap_setfilter")
                .ok()?;
            let free_code = lib
                .get::<unsafe extern "C" fn(*mut Program)>(b"pcap_freecode")
                .ok()?;
            let nonblock = lib
                .get::<unsafe extern "C" fn(Handle, c_int, *mut c_char) -> c_int>(
                    b"pcap_setnonblock",
                )
                .ok()?;
            let next = *lib.get::<Next>(b"pcap_next_ex").ok()?;
            let close = *lib.get::<Close>(b"pcap_close").ok()?;

            if find(&mut devices, error.as_mut_ptr()) != 0 || devices.is_null() {
                return None;
            }
            let mut cursor = devices;
            while let Some(device) = cursor.as_ref() {
                cursor = device.next;
                const LOOPBACK: u32 = 1;
                const UP: u32 = 2;
                const STATUS_MASK: u32 = 0x30;
                const DISCONNECTED: u32 = 0x20;
                if device.flags & (LOOPBACK | UP) != UP
                    || device.flags & STATUS_MASK == DISCONNECTED
                    || device.name.is_null()
                {
                    continue;
                }
                // Non-promiscuous, short read timeout, Ethernet adapters only.
                let handle = open(device.name, 65535, 0, 10, error.as_mut_ptr());
                if handle.is_null() {
                    continue;
                }
                let mut program = Program {
                    len: 0,
                    instructions: ptr::null_mut(),
                };
                if datalink(handle) == 1
                    && compile(handle, &mut program, filter.as_ptr(), 1, u32::MAX) == 0
                {
                    let installed = set_filter(handle, &mut program) == 0;
                    free_code(&mut program);
                    if installed && nonblock(handle, 1, error.as_mut_ptr()) == 0 {
                        handles.push_back(handle);
                        continue;
                    }
                }
                close(handle);
            }
            free(devices);
            if handles.is_empty() {
                return None;
            }
            tracing::info!(
                "Npcap supplemental game capture active on {} interface(s)",
                handles.len()
            );
            Some(Self {
                handles,
                next,
                close,
                _library: lib,
            })
        }
    }

    pub(super) fn poll(&mut self) -> Option<Packet> {
        for _ in 0..self.handles.len() {
            let handle = self.handles.pop_front()?;
            let mut header = ptr::null();
            let mut data = ptr::null();
            // SAFETY: handle is open, and both output pointers are writable.
            let result = unsafe { (self.next)(handle, &mut header, &mut data) };
            if result < 0 {
                // SAFETY: removed from the queue, closed exactly once.
                unsafe { (self.close)(handle) };
                tracing::warn!("Npcap interface stopped; PktMon capture continues");
                continue;
            }
            self.handles.push_back(handle);
            if result == 1 && !header.is_null() && !data.is_null() {
                // SAFETY: pcap_next_ex supplies captured bytes until the next
                // read on this handle. The parser copies the UDP payload.
                let packet =
                    unsafe { std::slice::from_raw_parts(data, (*header).captured as usize) };
                if let Some(mut packet) = Packet::parse(FrameKind::Ethernet, packet) {
                    packet.evidence_only = packet.datagram.direction == frame::Direction::Outgoing;
                    return Some(packet);
                }
            }
        }
        None
    }
}

impl Drop for Supplement {
    fn drop(&mut self) {
        for handle in self.handles.drain(..) {
            // SAFETY: every handle is uniquely owned and the DLL is still loaded.
            unsafe { (self.close)(handle) };
        }
    }
}
