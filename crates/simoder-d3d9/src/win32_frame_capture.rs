#![allow(unsafe_code)]

//! Bridge the native D3D9 render callback and the host's bounded capture request.

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::Once;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_IMAGE, MEM_PRIVATE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE, PAGE_EXECUTE_READ,
    PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY,
    VirtualQuery,
};

use crate::game_operation_state::{CaptureLedger, OperationScope};
use crate::renderer_frame::RendererFrame;
use crate::win32_window_dispatch::GameOperationView;

type SlotAccess = extern "C" fn(usize, usize, i32) -> usize;
type FrameInterest = extern "C" fn() -> i32;
type FrameClaim = extern "C" fn(usize, *mut i32) -> u64;
type FrameSink = extern "C" fn(u64, u32, u32, i32, *const u8);
type FrameFinish = extern "C" fn(u64, i32);

// SAFETY: Private C adapter compiled from this crate with the Windows SDK's D3D9 COM types.
unsafe extern "C" {
    fn simoder_d3d9_capture_init(
        slot: SlotAccess,
        interest: FrameInterest,
        claim: FrameClaim,
        sink: FrameSink,
        finish: FrameFinish,
    );
    fn simoder_d3d9_capture_factory(factory: *mut c_void);
}

static INITIALIZE: Once = Once::new();
static ORIGINALS: Mutex<OriginalMethods> = Mutex::new(OriginalMethods {
    create_device: None,
    present: None,
});
static QUEUE: Mutex<CaptureQueue> = Mutex::new(CaptureQueue {
    next_id: 0,
    request: None,
    present: None,
    qualified: None,
});
static FRAME_READY: Condvar = Condvar::new();
static RECEIPTS: Mutex<CaptureLedger<FrameContext>> = Mutex::new(CaptureLedger::new());
thread_local! {
    static RENDER_THREAD: Cell<bool> = const { Cell::new(false) };
}

/// Store one compatible original per method. Private COM vtables can be freed and recycled,
/// so no vtable address is retained beyond installation.
struct OriginalMethods {
    create_device: Option<usize>,
    present: Option<usize>,
}

/// One pending capture and at most one GPU readback, even if its requester expires.
struct CaptureQueue {
    next_id: u64,
    request: Option<Request>,
    present: Option<Present>,
    qualified: Option<GameOperationView>,
}

impl CaptureQueue {
    /// Find a pending request still eligible for this exact window binding.
    fn pending_request(&self, window: GameOperationView) -> Option<&Request> {
        self.request.as_ref().filter(|request| {
            request.context.window == window
                && request.context.is_current()
                && matches!(request.result, CaptureResult::Pending)
                && request.deadline > Instant::now()
        })
    }

    /// Allocate a process-local non-recycled capture or observation identity.
    fn allocate_id(&mut self) -> Option<u64> {
        self.next_id = self.next_id.checked_add(1)?;
        Some(self.next_id)
    }
}

/// One verified window presentation, with pixels retained only for an active capture.
struct Present {
    id: u64,
    window: GameOperationView,
    frame: Option<RendererFrame>,
}

/// Accepted pixels and the time their original Present completed.
struct CapturedFrame {
    frame: RendererFrame,
    captured_at_unix_ms: u64,
    presented_at: Instant,
}

/// Bind capture coordinates to both the HWND lifetime and its client geometry.
#[derive(Clone, Copy, PartialEq, Eq)]
struct FrameContext {
    window: GameOperationView,
    geometry_revision: u64,
}

impl FrameContext {
    /// Resolve the current binding without altering the window or cursor.
    fn snapshot() -> Self {
        Self {
            geometry_revision: GameOperationView::frame_geometry_revision(),
            window: GameOperationView::snapshot(),
        }
    }

    /// Reject replacement, resize and DPI changes occurring during the capture or afterward.
    fn is_current(self) -> bool {
        self.window.is_bound()
            && self.geometry_revision == GameOperationView::frame_geometry_revision()
    }
}

/// Capture parameters and its eventual response, scoped to a single game-window binding.
struct Request {
    id: u64,
    context: FrameContext,
    deadline: Instant,
    result: CaptureResult,
}

/// Separate a driver failure from a frame that has yet to reach the render thread.
enum CaptureResult {
    Pending,
    Finished(Option<CapturedFrame>),
}

/// Attach to the standard factory while forwarding it, after pinning the hook's code.
///
/// # Safety
///
/// The object must be a live IDirect3D9 returned by the genuine system factory.
pub(crate) unsafe fn attach_factory(factory: usize) {
    if !crate::win32_loader::pin_proxy_code(attach_factory as *const ()) {
        return;
    }
    INITIALIZE.call_once(|| {
        // SAFETY: These synchronous callbacks remain valid for the pinned module's lifetime.
        unsafe {
            simoder_d3d9_capture_init(
                access_slot,
                want_frame,
                claim_frame,
                receive_frame,
                finish_frame,
            );
        }
    });
    // SAFETY: The caller owns a live reference throughout the call.
    unsafe { simoder_d3d9_capture_factory(factory as *mut c_void) };
}

/// True only if a successful Present targeted the current window binding.
pub(crate) fn renderer_observed() -> bool {
    QUEUE
        .lock()
        .qualified
        .is_some_and(|window| window.is_bound())
}

/// Wait for a fresh render callback without posting work to the game window or desktop.
pub(crate) fn capture(timeout_ms: u32) -> Option<String> {
    let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
    capture_scoped(deadline).map(|capture| capture.response)
}

/// A completed capture before the native ABI publishes its bytes to the caller.
pub(crate) struct ScopedCapture {
    id: u64,
    context: FrameContext,
    presented_at: Instant,
    pub(crate) response: String,
}

impl ScopedCapture {
    /// Check that the target window and geometry still match after rendering and encoding.
    pub(crate) fn is_current(&self) -> bool {
        self.context.is_current()
    }

    /// Retain the receipt only once the capture bytes fit in the caller's output buffer.
    pub(crate) fn issue(self, scope: OperationScope) {
        RECEIPTS.lock().issue(self.id, scope, self.context, self.presented_at);
    }
}

/// Check a capture receipt without trusting coordinates or authorizing input.
pub(crate) fn capture_receipt_valid(scope: OperationScope, id: u64) -> bool {
    let ledger = RECEIPTS.lock();
    let context = FrameContext::snapshot();
    ledger.contains(id, scope, &context, Instant::now()) && context.is_current()
}

/// Wait for a new frame while keeping geometry independent of the window dispatch queue.
pub(crate) fn capture_scoped(deadline: Instant) -> Option<ScopedCapture> {
    let context = FrameContext::snapshot();
    let window = context.window;
    if !context.is_current() || window.is_current() || RENDER_THREAD.with(Cell::get) {
        return None;
    }
    let mut queue = QUEUE.lock();
    if queue.qualified != Some(window) || queue.request.is_some() || queue.present.is_some() {
        return None;
    }
    let id = queue.allocate_id()?;
    queue.request = Some(Request {
        id,
        context,
        deadline,
        result: CaptureResult::Pending,
    });
    while let Some(request) = &queue.request {
        if matches!(request.result, CaptureResult::Finished(_)) || Instant::now() >= deadline {
            break;
        }
        FRAME_READY.wait_until(&mut queue, deadline);
    }
    let request = queue.request.take()?;
    drop(queue);
    let CaptureResult::Finished(Some(frame)) = request.result else {
        return None;
    };
    let response = frame.frame.reply(id, frame.captured_at_unix_ms)?;
    (request.context.is_current() && Instant::now() < deadline).then_some(ScopedCapture {
        id,
        context: request.context,
        presented_at: frame.presented_at,
        response,
    })
}

/// Register one SDK vtable slot and keep its original callable for the lifetime of the hook.
extern "C" fn access_slot(slot: usize, replacement: usize, device_slot: i32) -> usize {
    // SAFETY: These operations save and restore the calling thread's last error slot.
    let last_error = unsafe { GetLastError() };
    let original = find_or_patch_slot(slot, replacement, device_slot != 0);
    // SAFETY: Restore the error value obtained from this same thread.
    unsafe { SetLastError(last_error) };
    original
}

/// Keep only callbacks that the system D3D9 load reference will keep mapped.
fn find_or_patch_slot(slot: usize, replacement: usize, device_slot: bool) -> usize {
    let mut methods = ORIGINALS.lock();
    let saved = if device_slot {
        &mut methods.present
    } else {
        &mut methods.create_device
    };
    if slot == 0 {
        return saved.unwrap_or(0);
    }
    if replacement == 0 || !slot.is_multiple_of(align_of::<AtomicUsize>()) {
        return 0;
    }
    let Some(table_region) = query_region(slot) else {
        return 0;
    };
    // The Windows runtime can allocate the device vtable in private data storage.
    // That slot is borrowed only while CreateDevice still holds its returned reference.
    let in_supported_storage = in_system_d3d9(&table_region)
        || (device_slot
            && table_region.Type == MEM_PRIVATE
            && table_region.Protect == PAGE_READWRITE);
    let offset = slot - table_region.BaseAddress as usize;
    if !in_supported_storage
        || !matches!(
            table_region.Protect,
            PAGE_READONLY
                | PAGE_READWRITE
                | PAGE_WRITECOPY
                | PAGE_EXECUTE_READ
                | PAGE_EXECUTE_READWRITE
                | PAGE_EXECUTE_WRITECOPY
        )
        || offset.saturating_add(size_of::<usize>()) > table_region.RegionSize
    {
        return 0;
    }
    // SAFETY: The SDK adapter supplies the slot of a known live COM interface.
    let original = unsafe { AtomicUsize::from_ptr(slot as *mut usize).load(Ordering::Acquire) };
    if original == replacement {
        return saved.unwrap_or(0);
    }
    if saved.is_some_and(|value| value != original)
        || !query_region(original).is_some_and(|region| {
            in_system_d3d9(&region)
                && matches!(
                    region.Protect,
                    PAGE_EXECUTE
                        | PAGE_EXECUTE_READ
                        | PAGE_EXECUTE_READWRITE
                        | PAGE_EXECUTE_WRITECOPY
                )
        })
    {
        return 0;
    }
    // SAFETY: The SDK supplied a live aligned slot. The proxy is pinned and hook entry locks
    // this same table to wait for publication of the exact original.
    let exchange = unsafe {
        crate::win32_pointer_slot::compare_exchange_pointer_slot(slot, original, replacement)
    };
    if let Ok(exchange) = exchange
        && exchange.previous == original
    {
        // A successful exchange remains reachable even if the OS cannot restore protection.
        *saved = Some(original);
        drop(methods);
        if !exchange.protection_restored {
            crate::win32_loader::emit_log(
                simoder_core::LogLevel::Warning,
                simoder_core::LogSourceType::Loader,
                "simoder.frame",
                "Could not restore a D3D9 dispatch slot's page protection",
            );
        }
        return original;
    }
    0
}

/// Read the live mapping for a non-null address supplied by the SDK adapter.
fn query_region(address: usize) -> Option<MEMORY_BASIC_INFORMATION> {
    if address == 0 {
        return None;
    }
    let mut region = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: VirtualQuery reads the mapping for an address value and writes into the local buffer.
    let size = unsafe {
        VirtualQuery(
            address as *const c_void,
            &mut region,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    (size == size_of::<MEMORY_BASIC_INFORMATION>() && region.State == MEM_COMMIT).then_some(region)
}

/// Identify storage whose lifetime is anchored by the retained system D3D9 image.
fn in_system_d3d9(region: &MEMORY_BASIC_INFORMATION) -> bool {
    region.Type == MEM_IMAGE
        && region.AllocationBase as usize == crate::win32_loader::system_d3d9_module()
}

/// Skip swap-chain queries unless a new binding needs observation or a capture is pending.
extern "C" fn want_frame() -> i32 {
    RENDER_THREAD.with(|flag| flag.set(true));
    let window = GameOperationView::snapshot();
    i32::from(
        window.is_bound()
            && QUEUE.try_lock().is_some_and(|queue| {
                queue.present.is_none()
                    && (queue.qualified != Some(window) || queue.pending_request(window).is_some())
            }),
    )
}

/// Admit a Present only for the exact current game window and its binding generation.
extern "C" fn claim_frame(destination: usize, copy_pixels: *mut i32) -> u64 {
    let window = GameOperationView::snapshot();
    if !window.matches_window(destination) || copy_pixels.is_null() {
        return 0;
    }
    let Some(mut queue) = QUEUE.try_lock() else {
        return 0;
    };
    if queue.present.is_some() {
        return 0;
    }
    let pending = queue.pending_request(window).map(|request| request.id);
    let id = match pending {
        Some(id) => id,
        None if queue.qualified != Some(window) => queue.allocate_id().unwrap_or(0),
        None => return 0,
    };
    if id == 0 {
        return 0;
    }
    queue.present = Some(Present {
        id,
        window,
        frame: None,
    });
    // SAFETY: The C adapter gives us a live writable out argument for this call.
    unsafe { copy_pixels.write(i32::from(pending.is_some())) };
    id
}

/// Copy the available color channels before the SDK adapter unlocks the staging surface.
extern "C" fn receive_frame(id: u64, width: u32, height: u32, pitch: i32, pixels: *const u8) {
    let may_copy = {
        let queue = QUEUE.lock();
        if !queue
            .present
            .as_ref()
            .is_some_and(|present| present.id == id)
        {
            return;
        }
        queue.request.as_ref().is_some_and(|request| {
            request.id == id && Instant::now() < request.deadline && request.context.is_current()
        })
    };
    let frame = if may_copy && !pixels.is_null() && valid_rows(width, height, pitch) {
        RendererFrame::sample(width, height, |x, y| {
            let offset = y as usize * pitch as usize + x as usize * 4;
            // SAFETY: The locked BGRA or BGRX surface provides the requested pixel.
            // Read only the color bytes, since X need not be initialized.
            unsafe {
                [
                    pixels.add(offset + 2).read(),
                    pixels.add(offset + 1).read(),
                    pixels.add(offset).read(),
                ]
            }
        })
    } else {
        None
    };
    let mut queue = QUEUE.lock();
    if let Some(present) = &mut queue.present
        && present.id == id
    {
        present.frame = frame;
    }
}

/// Publish only a frame that completed the ordinary device presentation.
extern "C" fn finish_frame(id: u64, presented: i32) {
    let mut queue = QUEUE.lock();
    if !queue
        .present
        .as_ref()
        .is_some_and(|present| present.id == id)
    {
        return;
    }
    let Some(present) = queue.present.take() else {
        return;
    };
    let accepted = presented != 0 && present.window.is_bound();
    queue.qualified = accepted.then_some(present.window);
    if let Some(request) = &mut queue.request
        && request.id == id
    {
        let frame = present
            .frame
            .filter(|_| accepted && request.context.is_current())
            .map(|frame| CapturedFrame {
                frame,
                captured_at_unix_ms: crate::win32_console::unix_time_ms(),
                presented_at: Instant::now(),
            });
        request.result = CaptureResult::Finished(frame);
        FRAME_READY.notify_one();
    }
}

/// Check the pointer offset range before consuming pitched D3D9 rows.
fn valid_rows(width: u32, height: u32, pitch: i32) -> bool {
    width > 0
        && height > 0
        && pitch > 0
        && u64::from(width) * 4 <= pitch as u64
        && u64::from(height) * (pitch as u64) <= isize::MAX as u64
}
