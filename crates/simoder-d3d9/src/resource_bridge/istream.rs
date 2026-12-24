#![allow(unsafe_code)]

//! Read-only `EA::IO::IStream` COM-like vtable implementation for `DatabasePackedFile`.
//!
//! Supports both in-memory `Vec<u8>` overlays (`simoder.raw-resources`) and streaming file-backed
//! `.package` archives (`region.toon -> resources[]`) without copying multi-megabyte region
//! archives into 32-bit process virtual address space or writing any files to `SimCityData\`.

use std::ffi::c_void;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ptr::copy_nonoverlapping;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

use parking_lot::Mutex;

const ISTREAM_TYPE_MEMORY: u32 = 0x534D_4D53; // "SMMS"
const ACCESS_FLAG_READ: i32 = 1;
const STATE_SUCCESS: i32 = 0;

#[repr(C)]
struct IStreamVtable {
    dtor: unsafe extern "thiscall" fn(*mut InMemoryIStream, u32) -> *mut c_void,
    add_ref: unsafe extern "thiscall" fn(*mut InMemoryIStream) -> i32,
    release: unsafe extern "thiscall" fn(*mut InMemoryIStream) -> i32,
    get_type: unsafe extern "thiscall" fn(*const InMemoryIStream) -> u32,
    get_access_flags: unsafe extern "thiscall" fn(*const InMemoryIStream) -> i32,
    get_state: unsafe extern "thiscall" fn(*const InMemoryIStream) -> i32,
    close: unsafe extern "thiscall" fn(*mut InMemoryIStream) -> u8,
    get_size: unsafe extern "thiscall" fn(*const InMemoryIStream) -> u32,
    set_size: unsafe extern "thiscall" fn(*mut InMemoryIStream, u32) -> u8,
    get_position: unsafe extern "thiscall" fn(*const InMemoryIStream, i32) -> i32,
    set_position: unsafe extern "thiscall" fn(*mut InMemoryIStream, i32, i32) -> u8,
    get_available: unsafe extern "thiscall" fn(*const InMemoryIStream) -> u32,
    read: unsafe extern "thiscall" fn(*mut InMemoryIStream, *mut u8, u32) -> u32,
    flush: unsafe extern "thiscall" fn(*mut InMemoryIStream) -> u8,
    write: unsafe extern "thiscall" fn(*mut InMemoryIStream, *const u8, u32) -> u8,
}

/// The COM-compatible vtable is one function pointer per entry (15 slots on x86 and x64).
const _: () = assert!(std::mem::size_of::<IStreamVtable>() == 15 * std::mem::size_of::<usize>());

static ISTREAM_VTABLE: IStreamVtable = IStreamVtable {
    dtor: istream_dtor,
    add_ref: istream_add_ref,
    release: istream_release,
    get_type: istream_get_type,
    get_access_flags: istream_get_access_flags,
    get_state: istream_get_state,
    close: istream_close,
    get_size: istream_get_size,
    set_size: istream_set_size,
    get_position: istream_get_position,
    set_position: istream_set_position,
    get_available: istream_get_available,
    read: istream_read,
    flush: istream_flush,
    write: istream_write,
};

enum StreamBacking {
    Memory(Vec<u8>),
    /// Shared, immutable buffer owned by the runtime record (no per-mount copy).
    Shared(Arc<[u8]>),
    File(File),
}

struct StreamState {
    cursor: usize,
    backing: StreamBacking,
}

#[repr(C)]
pub(super) struct InMemoryIStream {
    vtable: *const IStreamVtable,
    ref_count: AtomicI32,
    len: usize,
    state: Mutex<StreamState>,
}

/// The vtable pointer must stay the first field: the vtable methods cast the interface
/// pointer back to [`InMemoryIStream`].
const _: () = assert!(std::mem::offset_of!(InMemoryIStream, vtable) == 0);

impl InMemoryIStream {
    pub(super) fn new_raw(data: Vec<u8>) -> *mut Self {
        let len = data.len();
        Box::into_raw(Box::new(Self {
            vtable: &raw const ISTREAM_VTABLE,
            ref_count: AtomicI32::new(1),
            len,
            state: Mutex::new(StreamState {
                cursor: 0,
                backing: StreamBacking::Memory(data),
            }),
        }))
    }

    /// Create an in-memory stream over a shared package buffer without copying its bytes.
    pub(super) fn new_shared_raw(data: Arc<[u8]>) -> *mut Self {
        let len = data.len();
        Box::into_raw(Box::new(Self {
            vtable: &raw const ISTREAM_VTABLE,
            ref_count: AtomicI32::new(1),
            len,
            state: Mutex::new(StreamState {
                cursor: 0,
                backing: StreamBacking::Shared(data),
            }),
        }))
    }

    pub(super) fn from_file_raw(file: File, len: usize) -> *mut Self {
        Box::into_raw(Box::new(Self {
            vtable: &raw const ISTREAM_VTABLE,
            ref_count: AtomicI32::new(1),
            len,
            state: Mutex::new(StreamState {
                cursor: 0,
                backing: StreamBacking::File(file),
            }),
        }))
    }
}

// SAFETY: COM-like `IStream` vtable destructor invoked by the engine on a live `InMemoryIStream*`; `flags` follows the standard `IUnknown` vtable convention.
unsafe extern "thiscall" fn istream_dtor(this: *mut InMemoryIStream, flags: u32) -> *mut c_void {
    if (flags & 1) != 0 && !this.is_null() {
        // SAFETY: Allocated via `Box::into_raw` in `InMemoryIStream::new_raw`.
        unsafe {
            drop(Box::from_raw(this));
        }
    }
    this.cast()
}

// SAFETY: `IStream::AddRef` vtable entry invoked with a live `InMemoryIStream*`; the atomic refcount is updated in place.
unsafe extern "thiscall" fn istream_add_ref(this: *mut InMemoryIStream) -> i32 {
    // SAFETY: Valid `InMemoryIStream` pointer owned by caller/refcount.
    let stream = unsafe { &*this };
    stream.ref_count.fetch_add(1, Ordering::AcqRel) + 1
}

// SAFETY: `IStream::Release` vtable entry invoked with a live `InMemoryIStream*`; only the `1 -> 0` transition frees the allocation.
pub(super) unsafe extern "thiscall" fn istream_release(this: *mut InMemoryIStream) -> i32 {
    // SAFETY: Valid `InMemoryIStream` pointer; drops only on the 1 -> 0 transition to prevent double-free.
    let prev = unsafe { (*this).ref_count.fetch_sub(1, Ordering::AcqRel) };
    if prev == 1 {
        // SAFETY: Last reference dropped; reclaims `Box<InMemoryIStream>`.
        unsafe {
            drop(Box::from_raw(this));
        }
        return 0;
    }
    prev.saturating_sub(1).max(0)
}

// SAFETY: `IStream::GetType` vtable entry; `_this` is ignored by the body and no pointer is dereferenced.
unsafe extern "thiscall" fn istream_get_type(_this: *const InMemoryIStream) -> u32 {
    ISTREAM_TYPE_MEMORY
}

// SAFETY: `IStream::GetAccessFlags` vtable entry; `_this` is ignored by the body and no pointer is dereferenced.
unsafe extern "thiscall" fn istream_get_access_flags(_this: *const InMemoryIStream) -> i32 {
    ACCESS_FLAG_READ
}

// SAFETY: `IStream::GetState` vtable entry; `_this` is ignored by the body and no pointer is dereferenced.
unsafe extern "thiscall" fn istream_get_state(_this: *const InMemoryIStream) -> i32 {
    STATE_SUCCESS
}

// SAFETY: `IStream::Close` vtable entry; `_this` is ignored by the body and no pointer is dereferenced.
unsafe extern "thiscall" fn istream_close(_this: *mut InMemoryIStream) -> u8 {
    1
}

// SAFETY: `IStream::GetSize` vtable entry invoked with a live `InMemoryIStream*`; reads the immutable `len` field.
unsafe extern "thiscall" fn istream_get_size(this: *const InMemoryIStream) -> u32 {
    // SAFETY: Valid `InMemoryIStream` pointer.
    unsafe { (*this).len as u32 }
}

unsafe extern "thiscall" fn istream_set_size(_this: *mut InMemoryIStream, _size: u32) -> u8 {
    0
}

// SAFETY: `IStream::GetPosition` vtable entry invoked with a live `InMemoryIStream*`; reads the mutex-protected stream cursor.
unsafe extern "thiscall" fn istream_get_position(
    this: *const InMemoryIStream,
    pos_type: i32,
) -> i32 {
    // SAFETY: Valid `InMemoryIStream` pointer.
    let stream = unsafe { &*this };
    let pos = stream.state.lock().cursor;
    match pos_type {
        0 => pos as i32,
        1 => 0,
        2 => (pos as isize - stream.len as isize) as i32,
        _ => -1,
    }
}

// SAFETY: `IStream::SetPosition` vtable entry invoked with a live `InMemoryIStream*`; updates the mutex-protected stream cursor.
unsafe extern "thiscall" fn istream_set_position(
    this: *mut InMemoryIStream,
    distance: i32,
    pos_type: i32,
) -> u8 {
    // SAFETY: Valid `InMemoryIStream` pointer.
    let stream = unsafe { &*this };
    let len = stream.len as isize;
    let mut guard = stream.state.lock();
    let target = match pos_type {
        0 => distance as isize,
        1 => (guard.cursor as isize).saturating_add(distance as isize),
        2 => len.saturating_add(distance as isize),
        _ => return 0,
    };
    if target < 0 || target > len {
        return 0;
    }
    guard.cursor = target as usize;
    1
}

// SAFETY: `IStream::GetAvailable` vtable entry invoked with a live `InMemoryIStream*`; reads the mutex-protected stream state.
unsafe extern "thiscall" fn istream_get_available(this: *const InMemoryIStream) -> u32 {
    // SAFETY: Valid `InMemoryIStream` pointer.
    let stream = unsafe { &*this };
    let pos = stream.state.lock().cursor;
    stream.len.saturating_sub(pos) as u32
}

// SAFETY: `IStream::Read` vtable entry invoked with a live `InMemoryIStream*`; the body validates the output pointer and range before copying.
unsafe extern "thiscall" fn istream_read(
    this: *mut InMemoryIStream,
    out_ptr: *mut u8,
    n_size: u32,
) -> u32 {
    if out_ptr.is_null() || n_size == 0 {
        return 0;
    }
    // SAFETY: Valid `InMemoryIStream` pointer.
    let stream = unsafe { &*this };
    let mut guard = stream.state.lock();
    let pos = guard.cursor;
    let avail = stream.len.saturating_sub(pos);
    let to_copy = avail.min(n_size as usize);
    if to_copy == 0 {
        return 0;
    }
    match &mut guard.backing {
        StreamBacking::Memory(data) => {
            // SAFETY: `out_ptr` is caller-provided buffer of at least `n_size` bytes; non-overlapping.
            unsafe {
                copy_nonoverlapping(data.as_ptr().add(pos), out_ptr, to_copy);
            }
            guard.cursor = pos + to_copy;
            to_copy as u32
        }
        StreamBacking::Shared(data) => {
            // SAFETY: `out_ptr` is caller-provided buffer of at least `n_size` bytes; non-overlapping.
            unsafe {
                copy_nonoverlapping(data.as_ptr().add(pos), out_ptr, to_copy);
            }
            guard.cursor = pos + to_copy;
            to_copy as u32
        }
        StreamBacking::File(file) => {
            if file.seek(SeekFrom::Start(pos as u64)).is_err() {
                return 0;
            }
            // SAFETY: `out_ptr` is a caller-provided writable buffer of at least `to_copy` bytes.
            let dst = unsafe { std::slice::from_raw_parts_mut(out_ptr, to_copy) };
            let mut read_total = 0usize;
            while read_total < to_copy {
                match file.read(&mut dst[read_total..]) {
                    Ok(0) => break,
                    Ok(n) => read_total += n,
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            guard.cursor = pos + read_total;
            read_total as u32
        }
    }
}

// SAFETY: `IStream::Flush` vtable entry; `_this` is ignored by the body and no pointer is dereferenced.
unsafe extern "thiscall" fn istream_flush(_this: *mut InMemoryIStream) -> u8 {
    1
}

// SAFETY: `IStream::Write` vtable entry invoked with a live `InMemoryIStream*`; the body validates buffer pointers and lengths and reports read-only failure.
unsafe extern "thiscall" fn istream_write(
    _this: *mut InMemoryIStream,
    _in_ptr: *const u8,
    _n_size: u32,
) -> u8 {
    0
}
