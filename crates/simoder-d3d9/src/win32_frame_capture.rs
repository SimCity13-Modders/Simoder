#![allow(unsafe_code)]

//! Bridge the native D3D9 presentation callback and the host's bounded capture request.
//!
//! Vtable slot ownership lives in [`crate::device_proxy::native`]; this module only supplies the
//! automation-host presentation-capture callbacks (`want_frame`, `claim_frame`, `receive_frame`,
//! `finish_frame`) and manages the bounded capture queue.

use std::cell::Cell;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

use crate::game_operation_state::{CaptureLedger, OperationScope};
use crate::renderer_frame::RendererFrame;
use crate::win32_window_dispatch::GameOperationView;

type FrameInterest = extern "C" fn() -> i32;
type FrameClaim = extern "C" fn(usize, *mut i32) -> u64;
type FrameSink = extern "C" fn(u64, u32, u32, i32, *const u8);
type FrameFinish = extern "C" fn(u64, i32);

// SAFETY: Private C adapter compiled from `src/d3d9_frame.c`; capture callbacks are present in every build.
unsafe extern "C" {
    fn simoder_d3d9_capture_callbacks_init(
        interest: FrameInterest,
        claim: FrameClaim,
        sink: FrameSink,
        finish: FrameFinish,
    );
}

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

/// One pending capture and at most one GPU readback, even if its requester expires.
struct CaptureQueue {
    next_id: u64,
    request: Option<Request>,
    present: Option<Present>,
    qualified: Option<GameOperationView>,
}

impl CaptureQueue {
    fn pending_request(&self, window: GameOperationView) -> Option<&Request> {
        self.request.as_ref().filter(|request| {
            request.context.window == window
                && request.context.is_current()
                && matches!(request.result, CaptureResult::Pending)
                && request.deadline > Instant::now()
        })
    }

    fn allocate_id(&mut self) -> Option<u64> {
        self.next_id = self.next_id.checked_add(1)?;
        Some(self.next_id)
    }
}

struct Present {
    id: u64,
    window: GameOperationView,
    frame: Option<RendererFrame>,
}

struct CapturedFrame {
    frame: RendererFrame,
    captured_at_unix_ms: u64,
    presented_at: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FrameContext {
    window: GameOperationView,
    geometry_revision: u64,
}

impl FrameContext {
    fn snapshot() -> Self {
        Self {
            geometry_revision: GameOperationView::frame_geometry_revision(),
            window: GameOperationView::snapshot(),
        }
    }

    fn is_current(self) -> bool {
        self.window.is_bound()
            && self.geometry_revision == GameOperationView::frame_geometry_revision()
    }
}

struct Request {
    id: u64,
    context: FrameContext,
    deadline: Instant,
    result: CaptureResult,
}

enum CaptureResult {
    Pending,
    Finished(Option<CapturedFrame>),
}

/// Publish the automation-host frame-capture callbacks onto the shared D3D9 proxy adapter.
pub(crate) fn init_callbacks() {
    // SAFETY: All four callbacks are process-lifetime functions in this pinned DLL.
    unsafe {
        simoder_d3d9_capture_callbacks_init(want_frame, claim_frame, receive_frame, finish_frame);
    }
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
        RECEIPTS
            .lock()
            .issue(self.id, scope, self.context, self.presented_at);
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
    if crate::win32_window_dispatch::game_window_minimized() {
        return None;
    }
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

fn valid_rows(width: u32, height: u32, pitch: i32) -> bool {
    width > 0
        && height > 0
        && pitch > 0
        && u64::from(width) * 4 <= pitch as u64
        && u64::from(height) * (pitch as u64) <= isize::MAX as u64
}
