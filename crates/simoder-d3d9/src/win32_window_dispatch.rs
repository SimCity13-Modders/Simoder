#![allow(unsafe_code)]

//! Owning-thread Win32 window subclassing, `WM_APP` dispatch, periodic UI timer,
//! and clean teardown for the verified game window thread.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{
    AtomicBool, AtomicIsize, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering,
};
use std::sync::mpsc::{self, SyncSender};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use windows_sys::Win32::Foundation::{GetLastError, POINT, RECT, SetLastError};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::System::Console::GetConsoleWindow;
use windows_sys::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture,
};
use windows_sys::Win32::UI::WindowsAndMessaging::IsIconic;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, EnumWindows, GetClassNameW, GetClientRect, GetCursorPos,
    GetPropW, GetSystemMetrics, GetWindowRect, GetWindowThreadProcessId, IsWindow, IsWindowVisible,
    KillTimer, PostMessageW, RemovePropW, SetPropW, SetTimer, SetWindowPos, WNDPROC,
};
#[cfg(target_pointer_width = "64")]
use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW};
#[cfg(target_pointer_width = "32")]
use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongW, SetWindowLongW};

type Handle = *mut c_void;
type Hwnd = *mut c_void;

use crate::ui_sync_limits::{ui_sync_health_timeout_ms, ui_sync_interval_ms};

const GWLP_WNDPROC: i32 = -4;
const WM_DESTROY: u32 = 0x0002;
const WM_NCDESTROY: u32 = 0x0082;
const WM_NCHITTEST: u32 = 0x0084;
const WM_TIMER: u32 = 0x0113;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_CAPTURECHANGED: u32 = 0x0215;
const WM_APP_SIMODER_SYNC: u32 = 0x8313;
const HTCLIENT: isize = 1;
const HTCAPTION: isize = 2;
const VK_LBUTTON: i32 = 0x01;
const VK_RBUTTON: i32 = 0x02;
const SM_SWAPBUTTON: i32 = 23;
const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOZORDER: u32 = 0x0004;
const SWP_NOACTIVATE: u32 = 0x0010;
const SIMODER_UI_TIMER_ID: usize = 0x534D_0001;
/// `DWMWINDOWATTRIBUTE::DWMWA_WINDOW_CORNER_PREFERENCE` from Windows 11 `dwmapi.h`.
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
/// `DWM_WINDOW_CORNER_PREFERENCE::DWMWCP_DEFAULT` (0) and `DWMWCP_DONOTROUND` (1).
const DWMWCP_DEFAULT: u32 = 0;
const DWMWCP_DONOTROUND: u32 = 1;

type WndProcFn =
    unsafe extern "system" fn(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
type UiTickCallback = fn(usize);

static PROP_NAME_W: OnceLock<Vec<u16>> = OnceLock::new();
static CURRENT_HWND: AtomicUsize = AtomicUsize::new(0);
static WINDOW_BINDING_REVISION: AtomicU64 = AtomicU64::new(0);
static FRAME_GEOMETRY_REVISION: AtomicU64 = AtomicU64::new(0);
static CURRENT_TID: AtomicU32 = AtomicU32::new(0);
static ORIGINAL_WNDPROC: AtomicIsize = AtomicIsize::new(0);
static DISPATCH_CLOSED: AtomicBool = AtomicBool::new(false);
static MODAL_OVERLAY_ACTIVE: AtomicBool = AtomicBool::new(false);
static LAST_TICK_MS: AtomicU64 = AtomicU64::new(0);
static DEV_UI_OVERLAY_STATE: OnceLock<Mutex<DevUiOverlayHitState>> = OnceLock::new();
static ACTIVE_CALLS: AtomicU32 = AtomicU32::new(0);

#[derive(Default)]
struct DevUiOverlayHitState {
    overlay_rect: Option<[f32; 4]>,
    drag_handle_rect: Option<[f32; 4]>,
    dragging: bool,
    last_norm_pos: Option<[f32; 2]>,
    pending_delta: [f32; 2],
    last_wake: Option<Instant>,
}

fn dev_ui_overlay_state() -> &'static Mutex<DevUiOverlayHitState> {
    DEV_UI_OVERLAY_STATE.get_or_init(|| Mutex::new(DevUiOverlayHitState::default()))
}

fn client_norm_from_lparam(hwnd: Hwnd, lparam: isize) -> Option<[f32; 2]> {
    let mut cr = RECT::default();
    // SAFETY: Queries client bounds of the verified attached `HWND`.
    if unsafe { GetClientRect(hwnd, &mut cr) } == 0 {
        return None;
    }
    let w = (cr.right - cr.left).max(1) as f32;
    let h = (cr.bottom - cr.top).max(1) as f32;
    let cx = (lparam & 0xFFFF) as i16 as f32;
    let cy = ((lparam >> 16) & 0xFFFF) as i16 as f32;
    Some([cx / w, cy / h])
}

fn rect_contains(rect: [f32; 4], pos: [f32; 2]) -> bool {
    pos[0] >= rect[0] && pos[0] <= rect[2] && pos[1] >= rect[1] && pos[1] <= rect[3]
}
static UI_TICK_CALLBACK: OnceLock<Mutex<Option<UiTickCallback>>> = OnceLock::new();
static PENDING_JS_EVALS: OnceLock<Mutex<VecDeque<PendingJsEval>>> = OnceLock::new();
static PENDING_MOD_ACTIONS: Mutex<VecDeque<PendingGameThreadCall<()>>> =
    Mutex::new(VecDeque::new());
static PENDING_GAME_OPERATIONS: Mutex<VecDeque<PendingGameThreadCall<String>>> =
    Mutex::new(VecDeque::new());

/// A closure queued to run on the owning game thread with a bounded, cancellable reply.
struct PendingGameThreadCall<R> {
    run: Box<dyn FnOnce() -> Result<R, String> + Send>,
    state: Arc<AtomicU8>,
    reply: SyncSender<Result<R, String>>,
}

/// Dispatch `run` to the owning game thread, or run it inline when already on that thread.
fn dispatch_to_game_thread<R: Send + 'static>(
    queue: &Mutex<VecDeque<PendingGameThreadCall<R>>>,
    limit: usize,
    op_name: &str,
    timeout: Duration,
    run: impl FnOnce() -> Result<R, String> + Send + 'static,
) -> Result<R, String> {
    if DISPATCH_CLOSED.load(Ordering::Acquire) || CURRENT_HWND.load(Ordering::Acquire) == 0 {
        return Err("game window dispatch is not ready".into());
    }
    // SAFETY: `GetCurrentThreadId` has no preconditions and is safe to call from any thread.
    if unsafe { GetCurrentThreadId() } == CURRENT_TID.load(Ordering::Acquire) {
        return run();
    }
    let (tx, rx) = mpsc::sync_channel(1);
    let state = Arc::new(AtomicU8::new(0));
    {
        let mut queue = queue.lock();
        if DISPATCH_CLOSED.load(Ordering::Acquire) || queue.len() >= limit {
            return Err("game window dispatch is closed or busy".into());
        }
        queue.push_back(PendingGameThreadCall {
            run: Box::new(run),
            state: Arc::clone(&state),
            reply: tx,
        });
    }
    wake_ui_dispatch();
    match rx.recv_timeout(timeout) {
        Ok(result) => result,
        Err(_)
            if state
                .compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire)
                .is_ok() =>
        {
            Err(format!("{op_name} timed out before execution"))
        }
        Err(_) => Err(format!(
            "{op_name} timed out after starting; outcome is unknown"
        )),
    }
}

/// Run every queued [`PendingGameThreadCall`] on the owning game thread.
fn drain_game_thread_calls<R: Send + 'static>(queue: &Mutex<VecDeque<PendingGameThreadCall<R>>>) {
    loop {
        let Some(call) = queue.lock().pop_front() else {
            break;
        };
        if call
            .state
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let result = (call.run)();
            let _ = call.reply.send(result);
        }
    }
}

/// Reject every queued call on shutdown without running it.
fn reject_game_thread_calls<R: Send>(queue: &Mutex<VecDeque<PendingGameThreadCall<R>>>) {
    for call in queue.lock().drain(..) {
        let _ = call.reply.send(Err("window dispatch shutting down".into()));
    }
}

/// Dispatch a host mod toggle to the game thread, canceling it if it has not started on timeout.
pub(crate) fn set_mod_enabled_on_game_thread(id: &str, enabled: bool) -> Result<(), String> {
    let id = id.to_string();
    dispatch_to_game_thread(
        &PENDING_MOD_ACTIONS,
        32,
        "mod action",
        Duration::from_secs(15),
        move || crate::win32_ui_sync::set_mod_enabled_from_host(&id, enabled),
    )
}

/// Dispatch a host debug-tool overlay install to the game thread, canceling it if not started on timeout.
pub(crate) fn install_debug_tool_overlay_on_game_thread(
    category: u32,
    ui_category: u32,
) -> Result<String, String> {
    dispatch_to_game_thread(
        &PENDING_GAME_OPERATIONS,
        8,
        "debug-tool overlay install",
        Duration::from_secs(15),
        move || crate::win32_ui_sync::install_debug_tool_overlay(category, ui_category),
    )
}

/// Run a host-owned operation on the bound game thread with cancellation before execution.
pub(crate) fn run_game_operation(
    script: &'static str,
    request: &str,
    timeout_ms: u32,
) -> Result<String, String> {
    let request = request.to_owned();
    run_game_operation_job(timeout_ms, move |view| view.evaluate(script, &request))
}

/// Exact game window generation captured by an accepted game-thread job.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct GameOperationView {
    window: usize,
    revision: u64,
}

impl GameOperationView {
    /// Capture the current window binding and its revision for a deferred operation.
    pub(crate) fn snapshot() -> Self {
        Self {
            revision: WINDOW_BINDING_REVISION.load(Ordering::Acquire),
            window: current_bound_window(),
        }
    }

    /// Check the exact binding without requiring the caller to own the window thread.
    pub(crate) fn is_bound(&self) -> bool {
        self.window != 0
            && current_bound_window() == self.window
            && WINDOW_BINDING_REVISION.load(Ordering::Acquire) == self.revision
            && !DISPATCH_CLOSED.load(Ordering::Acquire)
    }

    /// Identify the current client geometry, independently of the underlying window lifetime.
    pub(crate) fn frame_geometry_revision() -> u64 {
        FRAME_GEOMETRY_REVISION.load(Ordering::Acquire)
    }

    /// Check that the renderer targets the currently bound window.
    pub(crate) fn matches_window(&self, window: usize) -> bool {
        self.window == window && self.is_bound()
    }

    /// Validate the binding and owning thread before using the live game view.
    pub(crate) fn is_current(&self) -> bool {
        self.is_bound()
            // SAFETY: Reading the calling thread ID has no preconditions.
            && unsafe { GetCurrentThreadId() } == CURRENT_TID.load(Ordering::Acquire)
    }

    /// Evaluate on the captured binding without queuing through a replacement window.
    pub(crate) fn evaluate(&self, script: &str, request: &str) -> Result<String, String> {
        if !self.is_current() {
            return Err("game window binding changed before execution".into());
        }
        crate::eawebkit_bridge::eval_active_view_script(self.window, script, request)
    }
}

/// Submit a bounded game operation against the current window binding.
pub(crate) fn run_game_operation_job(
    timeout_ms: u32,
    run: impl FnOnce(GameOperationView) -> Result<String, String> + Send + 'static,
) -> Result<String, String> {
    let view = GameOperationView::snapshot();
    dispatch_to_game_thread(
        &PENDING_GAME_OPERATIONS,
        8,
        "game operation",
        Duration::from_millis(u64::from(timeout_ms)),
        move || {
            if !view.is_current() {
                return Err("game window binding changed before execution".into());
            }
            run(view)
        },
    )
}

struct PendingJsEval {
    script: String,
    arg: String,
    cached: bool,
    reply: SyncSender<Result<String, String>>,
}

fn pending_js_evals() -> &'static Mutex<VecDeque<PendingJsEval>> {
    PENDING_JS_EVALS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn drain_pending_js_evals(hwnd_val: usize) {
    loop {
        let next = pending_js_evals().lock().pop_front();
        let Some(req) = next else {
            break;
        };
        let res = if req.cached {
            crate::eawebkit_bridge::eval_active_view_script_cached(hwnd_val, &req.script, &req.arg)
        } else {
            crate::eawebkit_bridge::eval_active_view_script(hwnd_val, &req.script, &req.arg)
        };
        let _ = req.reply.send(res);
    }
}

/// Evaluate a strict-ES5 JS function on the verified game window owning thread (`WM_APP_SIMODER_SYNC`).
pub fn eval_js_on_game_thread(script: &str, arg: &str, timeout_ms: u32) -> Result<String, String> {
    eval_js_on_game_thread_inner(script, arg, timeout_ms, false)
}

/// Evaluate an approved `dev_ui` overlay with per-page function caching.
#[allow(dead_code)]
pub fn eval_dev_ui_on_game_thread(
    script: &str,
    arg: &str,
    timeout_ms: u32,
) -> Result<String, String> {
    eval_js_on_game_thread_inner(script, arg, timeout_ms, true)
}

fn eval_js_on_game_thread_inner(
    script: &str,
    arg: &str,
    timeout_ms: u32,
    cached: bool,
) -> Result<String, String> {
    if DISPATCH_CLOSED.load(Ordering::Acquire) {
        return Err("game window dispatch is closed".into());
    }
    let hwnd_val = CURRENT_HWND.load(Ordering::Acquire);
    let tid = CURRENT_TID.load(Ordering::Acquire);
    if hwnd_val == 0 || tid == 0 {
        return Err("game window dispatch is not ready".into());
    }
    // SAFETY: Queries current Win32 thread ID.
    let current_tid = unsafe { GetCurrentThreadId() };
    if current_tid == tid {
        return if cached {
            crate::eawebkit_bridge::eval_active_view_script_cached(hwnd_val, script, arg)
        } else {
            crate::eawebkit_bridge::eval_active_view_script(hwnd_val, script, arg)
        };
    }
    let (tx, rx) = mpsc::sync_channel(1);
    pending_js_evals().lock().push_back(PendingJsEval {
        script: script.to_string(),
        arg: arg.to_string(),
        cached,
        reply: tx,
    });
    wake_ui_dispatch();
    let wait = Duration::from_millis(timeout_ms.clamp(100, 15_000) as u64);
    rx.recv_timeout(wait)
        .map_err(|err| format!("EAWebKit UI eval timed out or canceled: {err}"))?
}

fn prop_name() -> &'static [u16] {
    PROP_NAME_W.get_or_init(|| {
        match crate::win32_cstr::to_wide_null("Simoder.Core.WindowAttachment.v2") {
            Ok(wide) => wide,
            // The constant property name never contains NUL; an empty buffer keeps the
            // OnceLock value well-formed if that invariant ever changed.
            Err(_) => vec![0],
        }
    })
}

fn callback_slot() -> &'static Mutex<Option<UiTickCallback>> {
    UI_TICK_CALLBACK.get_or_init(|| Mutex::new(None))
}

// SAFETY: Caller guarantees `hwnd` is a live window handle and `val` is the appropriate 32-bit `GWLP_WNDPROC` function pointer.
#[cfg(target_pointer_width = "32")]
unsafe fn set_wnd_long(hwnd: Hwnd, index: i32, val: isize) -> isize {
    // SAFETY: Caller ensures valid `HWND` and 32-bit `GWLP_WNDPROC` target.
    unsafe { SetWindowLongW(hwnd, index, val as i32) as isize }
}

// SAFETY: Caller guarantees `hwnd` is a live window handle and `val` is the appropriate 64-bit `GWLP_WNDPROC` function pointer.
#[cfg(target_pointer_width = "64")]
unsafe fn set_wnd_long(hwnd: Hwnd, index: i32, val: isize) -> isize {
    // SAFETY: Caller ensures valid `HWND` and 64-bit `GWLP_WNDPROC` target.
    unsafe { SetWindowLongPtrW(hwnd, index, val) }
}

// SAFETY: Caller guarantees `hwnd` is a live window handle; `index` selects a valid window-long slot.
#[cfg(target_pointer_width = "32")]
unsafe fn get_wnd_long(hwnd: Hwnd, index: i32) -> isize {
    // SAFETY: Caller ensures valid `HWND`.
    unsafe { GetWindowLongW(hwnd, index) as isize }
}

// SAFETY: Caller guarantees `hwnd` is a live window handle; `index` selects a valid window-long slot.
#[cfg(target_pointer_width = "64")]
unsafe fn get_wnd_long(hwnd: Hwnd, index: i32) -> isize {
    // SAFETY: Caller ensures valid `HWND`.
    unsafe { GetWindowLongPtrW(hwnd, index) }
}

struct ActiveCallGuard;
impl Drop for ActiveCallGuard {
    fn drop(&mut self) {
        ACTIVE_CALLS.fetch_sub(1, Ordering::AcqRel);
    }
}

// SAFETY: WndProc installed as the subclass router; Windows invokes it with a live `HWND`, message, and arguments on the owning thread, and only validated messages are forwarded.
unsafe extern "system" fn router_wndproc(
    hwnd: Hwnd,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    ACTIVE_CALLS.fetch_add(1, Ordering::AcqRel);
    let _guard = ActiveCallGuard;

    let hwnd_val = hwnd as usize;
    let orig = ORIGINAL_WNDPROC.load(Ordering::Acquire);
    let attached = !DISPATCH_CLOSED.load(Ordering::Acquire)
        && hwnd_val != 0
        && hwnd_val == CURRENT_HWND.load(Ordering::Acquire)
        // SAFETY: Queries property stamped on subclassed `HWND`.
        && unsafe { GetPropW(hwnd, prop_name().as_ptr()) as usize } == hwnd_val
        // SAFETY: Confirms we are running on the verified window thread.
        && unsafe { GetCurrentThreadId() } == CURRENT_TID.load(Ordering::Acquire);

    if attached {
        if msg == windows_sys::Win32::UI::WindowsAndMessaging::WM_SIZE
            || msg == windows_sys::Win32::UI::WindowsAndMessaging::WM_DPICHANGED
        {
            FRAME_GEOMETRY_REVISION.fetch_add(1, Ordering::AcqRel);
        }
        if msg == WM_DESTROY || msg == WM_NCDESTROY {
            detach_bound_window(hwnd_val);
        } else if msg == WM_APP_SIMODER_SYNC || (msg == WM_TIMER && wparam == SIMODER_UI_TIMER_ID) {
            LAST_TICK_MS.store(crate::win32_console::unix_time_ms(), Ordering::Release);
            drain_pending_js_evals(hwnd_val);
            drain_game_thread_calls(&PENDING_MOD_ACTIONS);
            drain_game_thread_calls(&PENDING_GAME_OPERATIONS);
            let callback = *callback_slot().lock();
            if let Some(cb) = callback {
                cb(hwnd_val);
            }
            if msg == WM_APP_SIMODER_SYNC {
                return 0;
            }
        } else if msg == WM_LBUTTONDOWN {
            if let Some(pos) = client_norm_from_lparam(hwnd, lparam) {
                let mut st = dev_ui_overlay_state().lock();
                if let Some(handle) = st.drag_handle_rect
                    && rect_contains(handle, pos)
                {
                    st.dragging = true;
                    st.last_norm_pos = Some(pos);
                    st.pending_delta = [0.0, 0.0];
                    st.last_wake = None;
                    drop(st);
                    // SAFETY: Captures mouse for the verified attached `HWND` until `WM_LBUTTONUP`.
                    unsafe {
                        let _ = SetCapture(hwnd);
                    }
                    return 0;
                }
            }
        } else if msg == WM_MOUSEMOVE {
            let mut should_wake = false;
            let mut is_dragging = false;
            {
                let mut st = dev_ui_overlay_state().lock();
                if st.dragging {
                    is_dragging = true;
                    if let Some(pos) = client_norm_from_lparam(hwnd, lparam) {
                        if let Some(prev) = st.last_norm_pos {
                            st.pending_delta[0] += pos[0] - prev[0];
                            st.pending_delta[1] += pos[1] - prev[1];
                        }
                        st.last_norm_pos = Some(pos);
                    }
                    let now = Instant::now();
                    if st
                        .last_wake
                        .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(16))
                    {
                        st.last_wake = Some(now);
                        should_wake = true;
                    }
                }
            }
            if is_dragging {
                if should_wake {
                    wake_ui_dispatch();
                }
                return 0;
            }
        } else if msg == WM_LBUTTONUP || msg == WM_CAPTURECHANGED {
            let was_dragging = {
                let mut st = dev_ui_overlay_state().lock();
                let was = st.dragging;
                st.dragging = false;
                st.last_norm_pos = None;
                was
            };
            if was_dragging {
                if msg == WM_LBUTTONUP {
                    // SAFETY: Releases mouse capture acquired on `WM_LBUTTONDOWN`.
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                wake_ui_dispatch();
                return 0;
            }
        }
    }

    // SAFETY: Forwards message to captured original `WNDPROC` (or `DefWindowProcW`).
    let result = unsafe {
        if orig != 0 {
            let previous: WNDPROC = std::mem::transmute(orig);
            CallWindowProcW(previous, hwnd, msg, wparam, lparam)
        } else {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    };

    if attached && msg == WM_NCHITTEST && result == HTCAPTION {
        if MODAL_OVERLAY_ACTIVE.load(Ordering::Acquire) {
            return HTCLIENT;
        }
        let (dragging, overlay_rect) = {
            let st = dev_ui_overlay_state().lock();
            (st.dragging, st.overlay_rect)
        };
        if dragging {
            return HTCLIENT;
        }
        if let Some(rect) = overlay_rect {
            let sx = (lparam & 0xFFFF) as i16 as i32;
            let sy = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut wr = RECT::default();
            // SAFETY: Queries bounding rectangle of the verified attached `HWND`.
            if unsafe { GetWindowRect(hwnd, &mut wr) } != 0 {
                let w = (wr.right - wr.left).max(1) as f32;
                let h = (wr.bottom - wr.top).max(1) as f32;
                let nx = (sx - wr.left) as f32 / w;
                let ny = (sy - wr.top) as f32 / h;
                if rect_contains(rect, [nx, ny]) {
                    return HTCLIENT;
                }
            }
        }
    }

    if msg == WM_NCDESTROY && hwnd_val == CURRENT_HWND.load(Ordering::Acquire) {
        // SAFETY: Cleans window property before window destruction completes.
        unsafe {
            let _ = RemovePropW(hwnd, prop_name().as_ptr());
        }
        CURRENT_HWND.store(0, Ordering::Release);
    }

    result
}

/// Track whether a Simoder modal overlay is open so caption drag hit-testing yields to DOM clicks.
pub fn set_modal_overlay_active(active: bool) {
    MODAL_OVERLAY_ACTIVE.store(active, Ordering::Release);
}

/// Track the normalized `[left, top, right, bottom]` rectangles of any active `dev_ui` overlay
/// and its drag handle so `WM_NCHITTEST` and native Win32 drag capture operate smoothly.
#[allow(dead_code)]
pub fn set_dev_ui_overlay_rects(
    overlay_rect: Option<[f32; 4]>,
    drag_handle_rect: Option<[f32; 4]>,
) {
    let mut st = dev_ui_overlay_state().lock();
    st.overlay_rect = overlay_rect;
    st.drag_handle_rect = drag_handle_rect;
}

/// Drain any accumulated normalized `(dx, dy)` drag delta produced by Win32 drag-handle capture.
#[allow(dead_code)]
pub fn take_dev_ui_drag_delta() -> Option<[f32; 2]> {
    let mut st = dev_ui_overlay_state().lock();
    let [dx, dy] = st.pending_delta;
    if dx.abs() < 1e-5 && dy.abs() < 1e-5 {
        return None;
    }
    st.pending_delta = [0.0, 0.0];
    Some([dx, dy])
}

/// Configure the periodic owning-thread UI callback and wake signal.
pub fn configure_ui_tick(callback: UiTickCallback) {
    *callback_slot().lock() = Some(callback);
}

/// Return `true` when `class_name` belongs to an auxiliary/console/WebView2 window
/// rather than the primary `SimCity.exe` game window.
pub(crate) fn is_excluded_auxiliary_window_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "ConsoleWindowClass"
            | "PseudoConsoleWindow"
            | "CASCADIA_HOSTING_WINDOW_CLASS"
            | "Window Class"
            | "SimoderCrashReportWindow"
            | "Chrome_WidgetWin_0"
            | "Chrome_WidgetWin_1"
    ) || class_name.starts_with("tao")
        || class_name.starts_with("Wry")
}

/// Return `true` when a window's owning Win32 thread ID (`window_tid`) may host the
/// primary `SimCity.exe` `EAWebKit` view.
pub(crate) fn is_candidate_game_window_thread(
    window_tid: u32,
    expected_eawebkit_tid: Option<u32>,
    is_app_win_tid: bool,
) -> bool {
    if window_tid == 0 || is_app_win_tid {
        return false;
    }
    match expected_eawebkit_tid {
        Some(expected) => window_tid == expected,
        None => true,
    }
}

/// Locate the primary visible top-level window belonging to the current process,
/// excluding any attached console, crash-report, or standalone `AppWindow` (`tao`/`wry`).
pub fn find_primary_game_window() -> Option<usize> {
    struct Search {
        pid: u32,
        console_hwnd: usize,
        expected_tid: Option<u32>,
        best_hwnd: usize,
        best_area: i64,
    }

    // SAFETY: `EnumWindows` callback invoked synchronously with the live `HWND` and the stack `Search` pointer passed as `lparam`.
    unsafe extern "system" fn enum_cb(hwnd: Hwnd, lparam: isize) -> i32 {
        // SAFETY: Stack pointer `&mut search` valid during synchronous `EnumWindows`.
        let search = unsafe { &mut *(lparam as *mut Search) };
        if (hwnd as usize) == search.console_hwnd {
            return 1;
        }
        let mut pid: u32 = 0;
        // SAFETY: Valid `HWND` from `EnumWindows`.
        let tid = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if tid == 0
            || pid != search.pid
            || !is_candidate_game_window_thread(
                tid,
                search.expected_tid,
                crate::app_windows::is_app_window_thread(tid),
            )
        {
            return 1;
        }
        // SAFETY: Check visibility & area.
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return 1;
        }
        let mut class_buf = [0u16; 64];
        // SAFETY: Valid `HWND` and stack UTF-16 buffer.
        let class_len =
            unsafe { GetClassNameW(hwnd, class_buf.as_mut_ptr(), class_buf.len() as i32) };
        if class_len > 0 {
            let class_name = String::from_utf16_lossy(&class_buf[..class_len as usize]);
            if is_excluded_auxiliary_window_class(&class_name) {
                return 1;
            }
        }
        let mut rc = RECT::default();
        // SAFETY: Read outer window bounds.
        if unsafe { GetWindowRect(hwnd, &mut rc) } == 0 {
            return 1;
        }
        let area = ((rc.right - rc.left).max(0) as i64) * ((rc.bottom - rc.top).max(0) as i64);
        if area > search.best_area {
            search.best_area = area;
            search.best_hwnd = hwnd as usize;
        }
        1
    }

    // SAFETY: Current PID and console window handle lookup.
    let pid = unsafe { GetCurrentProcessId() };
    // SAFETY: Queries any console `HWND` attached to the current process.
    let console_hwnd = unsafe { GetConsoleWindow() } as usize;
    let mut search = Search {
        pid,
        console_hwnd,
        expected_tid: crate::eawebkit_bridge::eawebkit_owning_thread_id(),
        best_hwnd: 0,
        best_area: 0,
    };
    // SAFETY: Synchronous `EnumWindows` over stack `Search`.
    unsafe {
        let _ = EnumWindows(Some(enum_cb), &mut search as *mut Search as isize);
    }
    (search.best_hwnd != 0).then_some(search.best_hwnd)
}

/// Return the currently bound primary game window `HWND`, or `0` when none is bound.
pub fn current_bound_window() -> usize {
    CURRENT_HWND.load(Ordering::Acquire)
}

/// Whether the bound game window is currently minimized.
///
/// A minimized window cannot deliver a fresh presentation to the renderer capture path, so the
/// capture reports `no_frame` instead of waiting for a frame the minimized game will not present.
/// An obscured or occluded window is *not* minimized and keeps capturing normally.
pub(crate) fn game_window_minimized() -> bool {
    let window = current_bound_window();
    // SAFETY: `IsIconic` only inspects the window state; an invalid or unused handle returns zero.
    window != 0 && unsafe { IsIconic(window as Hwnd) } != 0
}

fn detach_bound_window(hwnd_val: usize) {
    if hwnd_val == 0 {
        return;
    }
    if CURRENT_HWND
        .compare_exchange(hwnd_val, 0, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    CURRENT_TID.store(0, Ordering::Release);
    LAST_TICK_MS.store(0, Ordering::Release);
    MODAL_OVERLAY_ACTIVE.store(false, Ordering::Release);
    let orig = ORIGINAL_WNDPROC.swap(0, Ordering::AcqRel);
    let hwnd = hwnd_val as Hwnd;
    // SAFETY: Detaches only if our `router_wndproc` remains topmost.
    unsafe {
        let _ = KillTimer(hwnd, SIMODER_UI_TIMER_ID);
        let _ = RemovePropW(hwnd, prop_name().as_ptr());
        if IsWindow(hwnd) != 0 {
            let router_ptr: WndProcFn = router_wndproc;
            if get_wnd_long(hwnd, GWLP_WNDPROC) == ((router_ptr as usize) as isize) && orig != 0 {
                let _ = set_wnd_long(hwnd, GWLP_WNDPROC, orig);
            }
        }
    }
}

/// Safely subclass `hwnd_val` once, stamp chain marker property, and start the configured UI sync timer.
pub fn bind_game_window(hwnd_val: usize) -> bool {
    if hwnd_val == 0 || DISPATCH_CLOSED.load(Ordering::Acquire) {
        return false;
    }
    let existing = CURRENT_HWND.load(Ordering::Acquire);
    if existing == hwnd_val {
        return true;
    }
    if existing != 0 {
        detach_bound_window(existing);
    }
    let hwnd = hwnd_val as Hwnd;
    // SAFETY: Verify valid in-process window before subclassing.
    unsafe {
        if IsWindow(hwnd) == 0 {
            return false;
        }
        let mut pid: u32 = 0;
        let tid = GetWindowThreadProcessId(hwnd, &mut pid);
        if tid == 0
            || pid != GetCurrentProcessId()
            || !is_candidate_game_window_thread(
                tid,
                crate::eawebkit_bridge::eawebkit_owning_thread_id(),
                crate::app_windows::is_app_window_thread(tid),
            )
        {
            return false;
        }
        if SetPropW(hwnd, prop_name().as_ptr(), hwnd as Handle) == 0 {
            return false;
        }
        SetLastError(0);
        let router_ptr: WndProcFn = router_wndproc;
        let prev = set_wnd_long(hwnd, GWLP_WNDPROC, (router_ptr as usize) as isize);
        if prev == 0 && GetLastError() != 0 {
            let _ = RemovePropW(hwnd, prop_name().as_ptr());
            return false;
        }
        ORIGINAL_WNDPROC.store(prev, Ordering::Release);
        CURRENT_TID.store(tid, Ordering::Release);
        WINDOW_BINDING_REVISION.fetch_add(1, Ordering::AcqRel);
        CURRENT_HWND.store(hwnd_val, Ordering::Release);
        LAST_TICK_MS.store(crate::win32_console::unix_time_ms(), Ordering::Release);
        let _ = SetTimer(hwnd, SIMODER_UI_TIMER_ID, ui_sync_interval_ms(), None);
        let _ = PostMessageW(hwnd, WM_APP_SIMODER_SYNC, 0, 0);
        true
    }
}

/// Verify that the bound window still exists, retains our `router_wndproc` subclass, and
/// continues receiving periodic timer ticks; self-heal if the game replaced `GWLP_WNDPROC`
/// or killed `SIMODER_UI_TIMER_ID` across a phase/window transition.
pub fn ensure_window_dispatch_healthy(hwnd_val: usize) -> Option<&'static str> {
    if hwnd_val == 0 || DISPATCH_CLOSED.load(Ordering::Acquire) {
        return None;
    }
    let hwnd = hwnd_val as Hwnd;
    // SAFETY: Checks window validity on the bound `HWND`.
    if unsafe { IsWindow(hwnd) } == 0 {
        detach_bound_window(hwnd_val);
        return Some("window destroyed");
    }
    let now_ms = crate::win32_console::unix_time_ms();
    let last_ms = LAST_TICK_MS.load(Ordering::Acquire);
    if now_ms.saturating_sub(last_ms) < u64::from(ui_sync_health_timeout_ms()) {
        return None;
    }
    // SAFETY: Queries current `GWLP_WNDPROC` on a verified live `HWND`.
    let current_proc = unsafe { get_wnd_long(hwnd, GWLP_WNDPROC) };
    let router_ptr: WndProcFn = router_wndproc;
    if current_proc != ((router_ptr as usize) as isize) {
        CURRENT_HWND.store(0, Ordering::Release);
        CURRENT_TID.store(0, Ordering::Release);
        ORIGINAL_WNDPROC.store(0, Ordering::Release);
        if bind_game_window(hwnd_val) {
            return Some("WNDPROC replaced");
        }
        return None;
    }
    // SAFETY: Re-arms `SIMODER_UI_TIMER_ID` and posts an immediate wake on the verified `HWND`.
    unsafe {
        let _ = SetTimer(hwnd, SIMODER_UI_TIMER_ID, ui_sync_interval_ms(), None);
        let _ = PostMessageW(hwnd, WM_APP_SIMODER_SYNC, 0, 0);
    }
    LAST_TICK_MS.store(now_ms, Ordering::Release);
    static LAST_REARM_LOG_MS: AtomicU64 = AtomicU64::new(0);
    let prev_log = LAST_REARM_LOG_MS.load(Ordering::Relaxed);
    if now_ms.saturating_sub(prev_log) >= 15_000
        && LAST_REARM_LOG_MS
            .compare_exchange(prev_log, now_ms, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    {
        Some("timer re-armed")
    } else {
        None
    }
}

/// Enqueue an immediate UI sync message onto the subclassed game window thread.
pub fn wake_ui_dispatch() {
    let hwnd_val = CURRENT_HWND.load(Ordering::Acquire);
    if hwnd_val != 0 && !DISPATCH_CLOSED.load(Ordering::Acquire) {
        // SAFETY: Non-blocking `PostMessageW` to currently bound game window.
        unsafe {
            let _ = PostMessageW(hwnd_val as Hwnd, WM_APP_SIMODER_SYNC, 0, 0);
        }
    }
}

/// Prevent further game dispatch without waiting on locks that the faulting thread may hold.
pub(crate) fn stop_window_dispatch_after_fault() {
    DISPATCH_CLOSED.store(true, Ordering::Release);
    MODAL_OVERLAY_ACTIVE.store(false, Ordering::Release);
}

/// Detach our window hook if topmost, stop timers, and reject further UI callbacks.
pub fn shutdown_window_dispatch() {
    stop_window_dispatch_after_fault();
    *callback_slot().lock() = None;
    reject_game_thread_calls(&PENDING_MOD_ACTIONS);
    reject_game_thread_calls(&PENDING_GAME_OPERATIONS);
    {
        let mut queue = pending_js_evals().lock();
        while let Some(req) = queue.pop_front() {
            let _ = req.reply.send(Err("window dispatch shutting down".into()));
        }
    }
    let hwnd_val = CURRENT_HWND.swap(0, Ordering::AcqRel);
    if hwnd_val == 0 {
        return;
    }
    let hwnd = hwnd_val as Hwnd;
    let orig = ORIGINAL_WNDPROC.load(Ordering::Acquire);
    // SAFETY: Detaches only if our `router_wndproc` remains topmost.
    unsafe {
        let _ = KillTimer(hwnd, SIMODER_UI_TIMER_ID);
        let _ = RemovePropW(hwnd, prop_name().as_ptr());
        if IsWindow(hwnd) != 0 {
            let router_ptr: WndProcFn = router_wndproc;
            if get_wnd_long(hwnd, GWLP_WNDPROC) == ((router_ptr as usize) as isize) && orig != 0 {
                let _ = set_wnd_long(hwnd, GWLP_WNDPROC, orig);
            }
        }
    }
}

/// Disable or restore Windows 11 DWM rounded corners on a live `HWND` (harmless no-op on older Windows).
pub(crate) fn set_window_sharp_corners(hwnd: usize, sharp: bool) {
    if hwnd == 0 {
        return;
    }
    let raw = hwnd as Hwnd;
    let pref = if sharp {
        DWMWCP_DONOTROUND
    } else {
        DWMWCP_DEFAULT
    };
    // SAFETY: `raw` is verified to be a live window via `IsWindow` before passing a valid 4-byte `u32` attribute.
    unsafe {
        if IsWindow(raw) != 0 {
            let _ = DwmSetWindowAttribute(
                raw,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const pref).cast::<c_void>(),
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}

/// Return whether the physical primary mouse button is currently pressed.
pub(crate) fn is_primary_mouse_button_down() -> bool {
    // SAFETY: `GetSystemMetrics` and `GetAsyncKeyState` are pure Win32 queries with no pointer arguments.
    unsafe {
        let vk = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
            VK_RBUTTON
        } else {
            VK_LBUTTON
        };
        (GetAsyncKeyState(vk) as u16 & 0x8000) != 0
    }
}

/// Return the current cursor position in screen coordinates.
pub(crate) fn query_cursor_screen_pos() -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    // SAFETY: `pt` is a valid stack-allocated `POINT` struct.
    if unsafe { GetCursorPos(&mut pt) } != 0 {
        Some((pt.x, pt.y))
    } else {
        None
    }
}

/// Return the outer `(left, top)` screen position of a live `HWND`.
pub(crate) fn query_window_outer_pos(hwnd_val: usize) -> Option<(i32, i32)> {
    if hwnd_val == 0 {
        return None;
    }
    let raw = hwnd_val as Hwnd;
    let mut rect = RECT::default();
    // SAFETY: `raw` is verified to be a live window via `IsWindow` before querying `GetWindowRect`.
    unsafe {
        if IsWindow(raw) != 0 && GetWindowRect(raw, &mut rect) != 0 {
            Some((rect.left, rect.top))
        } else {
            None
        }
    }
}

/// Relocate a live `HWND` to `(x, y)` in screen coordinates without resizing or changing Z-order.
pub(crate) fn move_window_outer_pos(hwnd_val: usize, x: i32, y: i32) {
    if hwnd_val == 0 {
        return;
    }
    let raw = hwnd_val as Hwnd;
    // SAFETY: `raw` is verified to be a live window via `IsWindow` before `SetWindowPos`.
    unsafe {
        if IsWindow(raw) != 0 {
            let _ = SetWindowPos(
                raw,
                null_mut(),
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

/// Return true when no `router_wndproc` frame is currently executing.
pub fn is_window_dispatch_drained() -> bool {
    ACTIVE_CALLS.load(Ordering::Acquire) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_app_window_and_wrong_thread_candidates() {
        assert!(!is_candidate_game_window_thread(9904, Some(28760), false));
        assert!(!is_candidate_game_window_thread(9904, None, true));
        assert!(!is_candidate_game_window_thread(0, None, false));
        assert!(is_candidate_game_window_thread(28760, Some(28760), false));
        assert!(is_candidate_game_window_thread(28760, None, false));
    }

    #[test]
    fn excludes_console_tao_and_webview_auxiliary_classes() {
        assert!(is_excluded_auxiliary_window_class("ConsoleWindowClass"));
        assert!(is_excluded_auxiliary_window_class("Window Class"));
        assert!(is_excluded_auxiliary_window_class("tao-window-123"));
        assert!(is_excluded_auxiliary_window_class("WryHost"));
        assert!(is_excluded_auxiliary_window_class("Chrome_WidgetWin_0"));
        assert!(!is_excluded_auxiliary_window_class("SimCityAppWindow"));
    }
}
