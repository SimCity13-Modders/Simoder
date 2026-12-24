#![forbid(unsafe_code)]

//! Synchronous invocation-chain runtime: per-target immutable snapshots, per-thread invocation
//! frames, pre/body/post execution, override chaining through next(), GetReturn and GetFunction,
//! and fail-closed fault isolation.
//!
//! Hot path: one atomic boolean load when no mod hooks exist. When mods are published, dispatch
//! borrows a pooled `Invocation` from a thread-local pool (no per-call `Arc<Mutex<HookFrame>>` or
//! `Arc<DispatchState>` allocation), reuses a thread-local fault vector and fixed callback-slot
//! table, and keeps the argument list inline for every catalogued target. Callbacks run without any
//! admin lock held; the published snapshot is an immutable `Arc` cloned from the target cell.
//!
//! A retired snapshot is dropped only after every reader that could still reference it has cloned
//! or released its reference; no reader ever touches a raw snapshot pointer.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;

use crate::hooks::frame::HookFrame;
use crate::hooks::targets::{TargetDescriptor, TargetId};
use crate::hooks::types::{HookId, HookKind, HookOwner};
use crate::hooks::value::{CallbackOutcome, HookFault, NativeValue, ValueType};

/// Maximum nested hook/override invocations (including next() calls).
pub const MAX_HOOK_DEPTH: u16 = 8;

/// Original-body or loader-base invoker used when an override calls next() or the body runs.
pub type BaseInvoker = Arc<dyn Fn(&mut HookFrame) -> Result<(), HookFault> + Send + Sync>;

/// Allocation-free base body used by the typed x86 adapters, or a shared closure retained for
/// host/script callers that need to capture state.
#[derive(Clone)]
pub(crate) enum BaseBody {
    /// Plain function pointer: dispatching a hooked adapter call allocates nothing for the base.
    #[cfg_attr(not(all(windows, target_arch = "x86", not(test))), allow(dead_code))]
    Fn(fn(&mut HookFrame) -> Result<(), HookFault>),
    /// Shared closure used by dynamic/test registries and script bindings.
    Shared(BaseInvoker),
}

impl BaseBody {
    /// Invoke the base/original body against the invocation frame.
    pub(crate) fn call(&self, frame: &mut HookFrame) -> Result<(), HookFault> {
        match self {
            Self::Fn(body) => body(frame),
            Self::Shared(body) => body(frame),
        }
    }
}

/// One language-neutral callback node.
pub trait HookCallback: Send + Sync {
    /// Invoke this callback for the given stage and invocation context.
    fn invoke(&self, kind: HookKind, ctx: &mut HookContext) -> Result<CallbackOutcome, HookFault>;
}

/// Closure adapter for host tests and simple native callbacks.
pub struct FnHookCallback<F> {
    f: F,
}

impl<F> FnHookCallback<F> {
    /// Wrap a closure with the hook callback contract.
    pub fn new(f: F) -> Self {
        Self { f }
    }
}

impl<F> HookCallback for FnHookCallback<F>
where
    F: Fn(HookKind, &mut HookContext) -> Result<CallbackOutcome, HookFault> + Send + Sync,
{
    /// Delegate the invocation to the wrapped closure.
    fn invoke(&self, kind: HookKind, ctx: &mut HookContext) -> Result<CallbackOutcome, HookFault> {
        (self.f)(kind, ctx)
    }
}

/// One callback node captured in an immutable chain snapshot.
#[derive(Clone)]
pub struct HookNode {
    /// Registration identity.
    pub id: HookId,
    /// Owning mod generation.
    pub owner: HookOwner,
    /// Participation kind.
    pub kind: HookKind,
    /// Per-owner uniqueness key.
    pub key: String,
    /// Explicit ordering priority (larger runs later / wins overrides).
    pub priority: i32,
    /// Monotonic registration sequence.
    pub order: u64,
    /// Callback implementation; None is a declaration-only no-op.
    pub callback: Option<Arc<dyn HookCallback>>,
    /// Shared liveness flag flipped on removal so in-flight snapshots skip retired nodes.
    pub active: Arc<AtomicBool>,
}

/// Immutable view of one target's active mod hooks.
pub struct ChainSnapshot {
    /// Pre hooks sorted ascending by ordering key.
    pub pre: Box<[HookNode]>,
    /// Override candidates sorted ascending; the last entry is the active winner.
    pub overrides: Box<[HookNode]>,
    /// Post hooks sorted ascending by ordering key.
    pub post: Box<[HookNode]>,
}

impl ChainSnapshot {
    /// Whether this snapshot has no callable mod nodes.
    pub fn is_empty(&self) -> bool {
        self.pre.is_empty() && self.overrides.is_empty() && self.post.is_empty()
    }
}

/// Build an empty immutable snapshot for body-only invocations with no mod nodes.
pub fn empty_snapshot() -> Arc<ChainSnapshot> {
    Arc::new(ChainSnapshot {
        pre: Vec::new().into_boxed_slice(),
        overrides: Vec::new().into_boxed_slice(),
        post: Vec::new().into_boxed_slice(),
    })
}

#[derive(Default)]
struct AdminState {
    active: Option<Arc<ChainSnapshot>>,
}

/// Per-target snapshot holder. Publication and reader snapshot cloning share `admin`; callbacks
/// run after the lock is released, so a removed snapshot is reclaimed only when no reader still
/// holds a clone.
pub struct TargetCell {
    target: &'static TargetDescriptor,
    has_mods: AtomicBool,
    version: AtomicU64,
    admin: Mutex<AdminState>,
}

impl TargetCell {
    /// Build an empty cell for one target descriptor.
    pub fn new(target: &'static TargetDescriptor) -> Self {
        Self {
            target,
            has_mods: AtomicBool::new(false),
            version: AtomicU64::new(0),
            admin: Mutex::new(AdminState::default()),
        }
    }

    /// Return the target descriptor owned by this cell.
    pub const fn target(&self) -> &'static TargetDescriptor {
        self.target
    }

    /// Fast-path check: whether any callable mod node is published.
    pub fn has_mods(&self) -> bool {
        self.has_mods.load(Ordering::Acquire)
    }

    /// Return the current publication version (used by GetFunction handles).
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    /// Publish a new snapshot (or None to disarm). Reader clones happen under `admin`, so a
    /// replaced snapshot is dropped only after every reader that could observe it has released
    /// its clone; the old `Arc` is dropped after the lock is released.
    pub fn publish(&self, snapshot: Option<Arc<ChainSnapshot>>) -> u64 {
        let (version, _old) = {
            let mut admin = self.admin.lock();
            let old = admin.active.take();
            let has_mods = snapshot.as_ref().is_some_and(|snap| !snap.is_empty());
            admin.active = if has_mods { snapshot } else { None };
            let version = self.version.fetch_add(1, Ordering::AcqRel) + 1;
            self.has_mods.store(has_mods, Ordering::Release);
            (version, old)
        };
        version
    }

    /// Return the publication version and a cloned active snapshot atomically under `admin`.
    pub(crate) fn snapshot_and_version(&self) -> (u64, Option<Arc<ChainSnapshot>>) {
        let admin = self.admin.lock();
        let version = self.version.load(Ordering::Acquire);
        let snapshot = admin.active.clone();
        (version, snapshot)
    }
}

/// One callback fault captured during a dispatch for observer logging.
#[derive(Debug, Clone)]
pub struct FaultRecord {
    /// Hook that failed, when attributable to a node.
    pub hook_id: Option<HookId>,
    /// Owner of the failed node.
    pub owner: Option<HookOwner>,
    /// Kind of the failed callback.
    pub kind: Option<HookKind>,
    /// Fault details.
    pub fault: HookFault,
}

impl FaultRecord {
    /// Format a diagnostic line for the hook observer log.
    pub fn message(&self) -> String {
        match (&self.kind, self.hook_id, &self.owner) {
            (Some(kind), Some(id), Some(owner)) => {
                format!("{kind} hook {id} ({owner}) failed: {}", self.fault)
            }
            (Some(kind), _, _) => format!("{kind} hook failed: {}", self.fault),
            _ => format!("hook dispatch failed: {}", self.fault),
        }
    }
}

/// Result of one target dispatch.
pub struct DispatchOutcome {
    /// Final frame after all callbacks and body execution.
    pub frame: HookFrame,
    /// Non-fatal callback faults isolated during the chain.
    pub faults: Vec<FaultRecord>,
    /// Fatal fault that aborted body/post execution (override fault, depth, base failure).
    pub fatal: Option<HookFault>,
}

impl DispatchOutcome {
    /// Whether the dispatch completed without a fatal fault.
    pub const fn is_ok(&self) -> bool {
        self.fatal.is_none()
    }
}

/// Maximum concurrent callback handles inside one invocation (override depth plus pre/post).
const CALLBACK_SLOT_CAPACITY: usize = MAX_HOOK_DEPTH as usize + 2;

/// Maximum per-thread pooled invocations kept for reuse between hooked calls.
const MAX_POOLED_INVOCATIONS: usize = 8;

/// One callback-handle liveness/self-token slot inside an `Invocation`.
struct CallbackSlot {
    active: AtomicBool,
    generation: AtomicU32,
    self_token: Mutex<Option<u64>>,
}

impl CallbackSlot {
    /// Build an inactive slot with generation zero.
    const fn new() -> Self {
        Self {
            active: AtomicBool::new(false),
            generation: AtomicU32::new(0),
            self_token: Mutex::new(None),
        }
    }
}

/// Reusable per-call state shared by the dispatcher and the callback handles it hands out.
struct Invocation {
    target: &'static TargetDescriptor,
    this: usize,
    snapshot: Mutex<Option<Arc<ChainSnapshot>>>,
    base: Mutex<Option<BaseBody>>,
    frame: Mutex<HookFrame>,
    faults: Mutex<Vec<FaultRecord>>,
    slots: [CallbackSlot; CALLBACK_SLOT_CAPACITY],
}

impl Invocation {
    /// Build a fresh invocation for one dispatch call.
    fn new(
        target: &'static TargetDescriptor,
        this: usize,
        snapshot: Arc<ChainSnapshot>,
        base: BaseBody,
        frame: HookFrame,
    ) -> Self {
        Self {
            target,
            this,
            snapshot: Mutex::new(Some(snapshot)),
            base: Mutex::new(Some(base)),
            frame: Mutex::new(frame),
            faults: Mutex::new(Vec::new()),
            slots: [const { CallbackSlot::new() }; CALLBACK_SLOT_CAPACITY],
        }
    }

    /// Take the invocation's thread-local pool entry or build a new one, installing this call's
    /// snapshot, base body and frame.
    fn acquire(
        target: &'static TargetDescriptor,
        this: usize,
        snapshot: Arc<ChainSnapshot>,
        base: BaseBody,
        frame: HookFrame,
    ) -> Arc<Self> {
        let pooled = INVOCATION_POOL.with(|pool| pool.borrow_mut().pop());
        if let Some(mut invocation) = pooled
            && let Some(reusable) = Arc::get_mut(&mut invocation)
        {
            reusable.target = target;
            reusable.this = this;
            *reusable.snapshot.lock() = Some(snapshot);
            *reusable.base.lock() = Some(base);
            *reusable.frame.lock() = frame;
            reusable.faults.lock().clear();
            return invocation;
        }
        Arc::new(Self::new(target, this, snapshot, base, frame))
    }

    /// Extract the final frame and faults, clear references that would let retained handles reach
    /// the base/snapshot after dispatch, and return the invocation to the thread-local pool when
    /// no callback handle outlived the dispatch.
    fn finish(self: Arc<Self>) -> (HookFrame, Vec<FaultRecord>) {
        let frame = self.frame.lock().clone();
        let faults = std::mem::take(&mut *self.faults.lock());
        let snapshot = self.snapshot.lock().take();
        let base = self.base.lock().take();
        drop((snapshot, base));
        if Arc::strong_count(&self) == 1 {
            for slot in &self.slots {
                slot.active.store(false, Ordering::Release);
                let _ = slot.self_token.lock().take();
            }
            INVOCATION_POOL.with(|pool| {
                let mut pool = pool.borrow_mut();
                if pool.len() < MAX_POOLED_INVOCATIONS {
                    pool.push(self);
                }
            });
        }
        (frame, faults)
    }

    /// Allocate one callback liveness slot for a new handle; None when all slots are in use.
    fn alloc_slot(&self) -> Option<(u16, u32)> {
        for (index, slot) in self.slots.iter().enumerate() {
            if !slot.active.load(Ordering::Acquire) {
                let previous = slot.generation.load(Ordering::Relaxed);
                let mut generation = previous.wrapping_add(1);
                if generation == 0 {
                    generation = 1;
                }
                slot.generation.store(generation, Ordering::Release);
                slot.self_token.lock().take();
                slot.active.store(true, Ordering::Release);
                return Some((u16::try_from(index).ok()?, generation));
            }
        }
        None
    }

    /// Borrow the liveness slot for `handle`, rejecting stale generations.
    fn slot_for(&self, handle: &FrameHandle) -> Option<&CallbackSlot> {
        let slot = self.slots.get(handle.slot as usize)?;
        (slot.generation.load(Ordering::Acquire) == handle.generation).then_some(slot)
    }

    /// Record one callback fault against this invocation.
    fn record_fault(&self, node: Option<&HookNode>, fault: HookFault) {
        self.faults.lock().push(FaultRecord {
            hook_id: node.map(|node| node.id),
            owner: node.map(|node| node.owner.clone()),
            kind: node.map(|node| node.kind),
            fault,
        });
    }

    /// Whether an equivalent fault was already recorded with its callback attribution.
    fn has_fault(&self, fault: &HookFault) -> bool {
        self.faults
            .lock()
            .iter()
            .any(|record| record.fault == *fault)
    }

    /// Clone the current base invoker, or fail closed when the invocation has already finished.
    fn base(&self) -> Result<BaseBody, HookFault> {
        self.base.lock().clone().ok_or(HookFault::StaleHandle)
    }

    /// Clone the current chain snapshot, or fail closed when the invocation has already finished.
    fn snapshot(&self) -> Result<Arc<ChainSnapshot>, HookFault> {
        self.snapshot.lock().clone().ok_or(HookFault::StaleHandle)
    }
}

thread_local! {
    static INVOCATION_POOL: RefCell<Vec<Arc<Invocation>>> = const { RefCell::new(Vec::new()) };
    static ACTIVE_FRAMES: RefCell<Vec<FrameHandle>> = const { RefCell::new(Vec::new()) };
    static DISPATCH_DEPTH: Cell<u16> = const { Cell::new(0) };
}

/// One per-thread handle to the innermost invocation frame.
///
/// Clones share the invocation's callback liveness slot; the slot is cleared when the callback
/// returns, so a retained Lua self handle cannot read or write the native receiver after its
/// invocation.
#[derive(Clone)]
pub struct FrameHandle {
    invocation: Arc<Invocation>,
    target: &'static TargetDescriptor,
    this: usize,
    slot: u16,
    generation: u32,
    kind: HookKind,
    next_level: Option<isize>,
    depth: u16,
}

/// One live self token bound to an active callback invocation.
struct LiveSelf {
    target: TargetId,
    this: usize,
    handle: FrameHandle,
}

static NEXT_SELF_TOKEN: AtomicU64 = AtomicU64::new(1);
static LIVE_SELF: OnceLock<Mutex<HashMap<u64, LiveSelf>>> = OnceLock::new();

fn live_self_table() -> &'static Mutex<HashMap<u64, LiveSelf>> {
    LIVE_SELF.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Register an unpredictable invocation token for one active callback receiver.
fn register_live_self(handle: &FrameHandle) -> u64 {
    let target = handle.target.id;
    let this = handle.this;
    let mut table = live_self_table().lock();
    loop {
        let counter = NEXT_SELF_TOKEN.fetch_add(1, Ordering::Relaxed);
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(counter);
        hasher.write_usize(this);
        let token = hasher.finish();
        if token != 0 && !table.contains_key(&token) {
            table.insert(
                token,
                LiveSelf {
                    target,
                    this,
                    handle: handle.clone(),
                },
            );
            return token;
        }
    }
}

/// Resolve a live self token for `target`, rejecting forged, expired or cross-target tokens.
pub(crate) fn resolve_live_self(token: u64, target: TargetId) -> Result<usize, HookFault> {
    let table = live_self_table().lock();
    let Some(entry) = table.get(&token) else {
        return Err(HookFault::NotAllowed(
            "GetFunction requires a live self handle captured from an active callback".into(),
        ));
    };
    if !entry.handle.is_active() {
        return Err(HookFault::NotAllowed(
            "self handle expired after its callback returned".into(),
        ));
    }
    if entry.target != target {
        return Err(HookFault::NotAllowed(
            "self handle belongs to a different target".into(),
        ));
    }
    Ok(entry.this)
}

fn revoke_live_self(token: u64) {
    live_self_table().lock().remove(&token);
}

impl FrameHandle {
    /// Build an active invocation handle with a fresh liveness slot.
    fn new(
        invocation: &Arc<Invocation>,
        kind: HookKind,
        next_level: Option<isize>,
        depth: u16,
    ) -> Result<Self, HookFault> {
        let (slot, generation) = invocation.alloc_slot().ok_or(HookFault::DepthExceeded)?;
        Ok(Self {
            target: invocation.target,
            this: invocation.this,
            invocation: Arc::clone(invocation),
            slot,
            generation,
            kind,
            next_level,
            depth,
        })
    }

    /// Whether the callback that created this handle is still executing.
    pub fn is_active(&self) -> bool {
        self.invocation
            .slot_for(self)
            .is_some_and(|slot| slot.active.load(Ordering::Acquire))
    }

    /// Return the invocation-scoped opaque self token used by `GetFunction`.
    pub(crate) fn live_self_token(&self) -> Result<u64, HookFault> {
        if !self.is_active() {
            return Err(HookFault::NotAllowed(
                "self handle is only valid during its callback invocation".into(),
            ));
        }
        let Some(slot) = self.invocation.slot_for(self) else {
            return Err(HookFault::StaleHandle);
        };
        let mut token_slot = slot.self_token.lock();
        if let Some(token) = *token_slot {
            return Ok(token);
        }
        let token = register_live_self(self);
        *token_slot = Some(token);
        Ok(token)
    }

    /// Return the callback stage that owns this frame.
    pub fn kind(&self) -> HookKind {
        self.kind
    }

    /// Return the target descriptor.
    pub fn target(&self) -> &'static TargetDescriptor {
        self.target
    }

    /// Return the receiver/this pointer supplied to the invocation.
    pub fn this(&self) -> usize {
        self.this
    }

    /// Return the declared argument count.
    pub fn arg_count(&self) -> usize {
        self.target.signature.args.len()
    }

    /// Return one declared argument name.
    pub fn arg_name(&self, index: usize) -> Option<&'static str> {
        self.target.signature.args.get(index).map(|spec| spec.name)
    }

    /// Look up an argument index by name.
    pub fn arg_index(&self, name: &str) -> Option<usize> {
        self.target
            .signature
            .args
            .iter()
            .position(|spec| spec.name == name)
    }

    /// Read one positional argument.
    pub fn get_arg(&self, index: usize) -> Result<NativeValue, HookFault> {
        self.invocation.frame.lock().arg(index)
    }

    /// Replace one positional argument.
    pub fn set_arg(&self, index: usize, value: NativeValue) -> Result<(), HookFault> {
        self.invocation.frame.lock().set_arg(index, value)
    }

    /// Read the current return/fallback value.
    pub fn get_return(&self) -> Option<NativeValue> {
        self.invocation.frame.lock().get_return()
    }

    /// Validate and replace the current return value.
    pub fn set_return(&self, value: NativeValue) -> Result<(), HookFault> {
        self.invocation.frame.lock().set_return(value)
    }

    /// Request blocking the body; pre callbacks only and refused on fixed loader base seams.
    pub fn block(&self) -> Result<(), HookFault> {
        if self.kind != HookKind::Pre {
            return Err(HookFault::NotAllowed(
                "block() is only valid from a pre callback".into(),
            ));
        }
        self.invocation.frame.lock().request_block()
    }

    /// Whether an override callback on this frame may call next().
    pub fn can_next(&self) -> bool {
        self.kind == HookKind::Override && self.next_level.is_some()
    }

    /// Invoke the next lower override or the base/original body.
    pub fn next(&self) -> Result<Option<NativeValue>, HookFault> {
        if self.kind != HookKind::Override {
            return Err(HookFault::NextNotAllowed);
        }
        let Some(level) = self.next_level else {
            return Err(HookFault::NextNotAllowed);
        };
        if self.depth >= MAX_HOOK_DEPTH {
            return Err(HookFault::DepthExceeded);
        }
        {
            let mut frame = self.invocation.frame.lock();
            frame.return_replaced = false;
            frame.override_called_next = true;
        }
        invoke_body(&self.invocation, level, self.depth.saturating_add(1))?;
        Ok(self.invocation.frame.lock().get_return())
    }

    /// Read a named self field from the live receiver while this invocation is active.
    ///
    /// Returns [`HookFault::NotAllowed`] after the callback returns, so a retained Lua self table
    /// cannot read freed or reused native memory.
    pub fn get_field(&self, name: &str) -> Result<NativeValue, HookFault> {
        if !self.is_active() {
            return Err(HookFault::NotAllowed(
                "self handle expired after its callback returned".into(),
            ));
        }
        self.invocation.frame.lock().get_field(name)
    }

    /// Write a named self field on the live receiver while this invocation is active.
    ///
    /// Returns [`HookFault::NotAllowed`] after the callback returns, so a retained Lua self table
    /// cannot write freed or reused native memory.
    pub fn set_field(&self, name: &str, value: NativeValue) -> Result<(), HookFault> {
        if !self.is_active() {
            return Err(HookFault::NotAllowed(
                "self handle expired after its callback returned".into(),
            ));
        }
        self.invocation.frame.lock().set_field(name, value)
    }
}

/// Callback-facing view of the current invocation frame.
pub struct HookContext {
    handle: FrameHandle,
}

impl HookContext {
    /// Return the callback stage.
    pub fn kind(&self) -> HookKind {
        self.handle.kind
    }

    /// Return a cloneable handle to the frame (used by language bindings for per-thread access).
    pub fn handle(&self) -> FrameHandle {
        self.handle.clone()
    }

    /// Return the target descriptor.
    pub fn target(&self) -> &'static TargetDescriptor {
        self.handle.target()
    }

    /// Return the declared argument count.
    pub fn arg_count(&self) -> usize {
        self.handle.arg_count()
    }

    /// Return one declared argument name.
    pub fn arg_name(&self, index: usize) -> Option<&'static str> {
        self.handle.arg_name(index)
    }

    /// Look up an argument index by name.
    pub fn arg_index(&self, name: &str) -> Option<usize> {
        self.handle.arg_index(name)
    }

    /// Read one positional argument.
    pub fn get_arg(&self, index: usize) -> Result<NativeValue, HookFault> {
        self.handle.get_arg(index)
    }

    /// Replace one positional argument.
    pub fn set_arg(&self, index: usize, value: NativeValue) -> Result<(), HookFault> {
        self.handle.set_arg(index, value)
    }

    /// Read the current return/fallback value.
    pub fn get_return(&self) -> Option<NativeValue> {
        self.handle.get_return()
    }

    /// Validate and replace the current return value.
    pub fn set_return(&self, value: NativeValue) -> Result<(), HookFault> {
        self.handle.set_return(value)
    }

    /// Request blocking the body; refused on fixed loader base seams.
    pub fn block(&self) -> Result<(), HookFault> {
        self.handle.block()
    }

    /// Invoke the next lower override or base/original body (override callbacks only).
    pub fn next(&self) -> Result<Option<NativeValue>, HookFault> {
        self.handle.next()
    }

    /// Read a named self field from the live receiver.
    pub fn get_field(&self, name: &str) -> Result<NativeValue, HookFault> {
        self.handle.get_field(name)
    }

    /// Write a named self field on the live receiver.
    pub fn set_field(&self, name: &str, value: NativeValue) -> Result<(), HookFault> {
        self.handle.set_field(name, value)
    }

    /// Return the native receiver pointer.
    pub fn this(&self) -> usize {
        self.handle.this()
    }
}

/// Bounds nested `dispatch_with`/`invoke_function` entries across native and script callbacks.
struct DispatchDepthGuard;

impl Drop for DispatchDepthGuard {
    fn drop(&mut self) {
        DISPATCH_DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

fn enter_dispatch_depth() -> Result<DispatchDepthGuard, HookFault> {
    DISPATCH_DEPTH.with(|depth| {
        let current = depth.get();
        if current >= MAX_HOOK_DEPTH {
            Err(HookFault::DepthExceeded)
        } else {
            depth.set(current + 1);
            Ok(DispatchDepthGuard)
        }
    })
}

/// Fail-closed outcome when nested dispatch entry exceeds [`MAX_HOOK_DEPTH`].
fn depth_exceeded_outcome(mut frame: HookFrame) -> DispatchOutcome {
    if frame.returns_value() {
        frame.apply_neutral_return();
    } else {
        frame.current_return = None;
    }
    DispatchOutcome {
        frame,
        faults: Vec::new(),
        fatal: Some(HookFault::DepthExceeded),
    }
}

/// Return the innermost active invocation frame for the current thread, if any.
pub fn current_frame() -> Option<FrameHandle> {
    ACTIVE_FRAMES.with(|frames| frames.borrow().last().cloned())
}

/// Whether the current thread is executing any hook callback frame.
pub fn in_dispatch() -> bool {
    ACTIVE_FRAMES.with(|frames| !frames.borrow().is_empty())
}

struct ActiveFrameGuard {
    handle: FrameHandle,
}

impl ActiveFrameGuard {
    fn push(handle: FrameHandle) -> Self {
        ACTIVE_FRAMES.with(|frames| frames.borrow_mut().push(handle.clone()));
        Self { handle }
    }
}

impl Drop for ActiveFrameGuard {
    fn drop(&mut self) {
        if let Some(slot) = self.handle.invocation.slot_for(&self.handle) {
            let token = slot.self_token.lock().take();
            if let Some(token) = token {
                revoke_live_self(token);
            }
            slot.active.store(false, Ordering::Release);
        }
        ACTIVE_FRAMES.with(|frames| {
            frames.borrow_mut().pop();
        });
    }
}

/// Push the active-frame guard and invoke one node's callback.
fn call_node(
    node: &HookNode,
    kind: HookKind,
    ctx: &mut HookContext,
) -> Result<CallbackOutcome, HookFault> {
    let Some(callback) = &node.callback else {
        return Ok(CallbackOutcome::Continue);
    };
    let _guard = ActiveFrameGuard::push(ctx.handle.clone());
    callback.invoke(kind, ctx)
}

/// Restore a pre callback's frame and receiver-field mutations after it fails or is refused.
fn rollback_pre(
    invocation: &Invocation,
    saved: HookFrame,
    fields: &[(u32, ValueType, NativeValue)],
) -> Option<HookFault> {
    let mut frame = invocation.frame.lock();
    *frame = saved;
    frame.restore_self_fields(fields).err()
}

/// Execute the selected body: level -1 is the base/original; levels >= 0 are override nodes.
fn invoke_body(invocation: &Arc<Invocation>, level: isize, depth: u16) -> Result<(), HookFault> {
    if level < 0 {
        let base = invocation.base()?;
        let mut frame = invocation.frame.lock();
        return base.call(&mut frame);
    }
    let snapshot = invocation.snapshot()?;
    let Some(node) = snapshot.overrides.get(level as usize) else {
        return Err(HookFault::TargetUnavailable(format!(
            "override level {level} is not present in the snapshot"
        )));
    };
    if !node.active.load(Ordering::Acquire) || node.callback.is_none() {
        return invoke_body(invocation, level - 1, depth);
    }
    if depth > MAX_HOOK_DEPTH {
        let fault = HookFault::DepthExceeded;
        invocation.record_fault(Some(node), fault.clone());
        return Err(fault);
    }
    {
        let mut frame = invocation.frame.lock();
        frame.return_replaced = false;
        frame.override_called_next = false;
    }
    let handle = match FrameHandle::new(invocation, HookKind::Override, Some(level - 1), depth) {
        Ok(handle) => handle,
        Err(fault) => {
            invocation.record_fault(Some(node), fault.clone());
            return Err(fault);
        }
    };
    let mut ctx = HookContext { handle };
    let outcome = match call_node(node, HookKind::Override, &mut ctx) {
        Ok(outcome) => outcome,
        Err(fault) => {
            invocation.record_fault(Some(node), fault.clone());
            return Err(fault);
        }
    };
    match outcome {
        CallbackOutcome::Continue => {}
        CallbackOutcome::Replace(value) => {
            if let Err(fault) = invocation.frame.lock().set_return(value) {
                invocation.record_fault(Some(node), fault.clone());
                return Err(fault);
            }
        }
        CallbackOutcome::Block => {
            let fault = HookFault::InvalidReturn("block is only valid from a pre callback".into());
            invocation.record_fault(Some(node), fault.clone());
            return Err(fault);
        }
    }
    let missing = {
        let frame = invocation.frame.lock();
        frame.returns_value() && !frame.return_replaced
    };
    if missing {
        let fault = HookFault::MissingReturn;
        invocation.record_fault(Some(node), fault.clone());
        return Err(fault);
    }
    Ok(())
}

/// Dispatch one target invocation through an immutable snapshot with an allocation-free base body.
pub(crate) fn dispatch_base(
    snapshot: Arc<ChainSnapshot>,
    target: &'static TargetDescriptor,
    frame: HookFrame,
    base: BaseBody,
) -> DispatchOutcome {
    let _depth = match enter_dispatch_depth() {
        Ok(guard) => guard,
        Err(fault) => {
            let mut outcome = depth_exceeded_outcome(frame);
            outcome.fatal = Some(fault);
            return outcome;
        }
    };
    let invocation = Invocation::acquire(target, frame.this, snapshot, base, frame);
    let snapshot = match invocation.snapshot() {
        Ok(snapshot) => snapshot,
        Err(fault) => {
            let (frame, faults) = invocation.finish();
            return DispatchOutcome {
                frame,
                faults,
                fatal: Some(fault),
            };
        }
    };
    let mut fatal: Option<HookFault> = None;

    // Pre chain: each candidate is isolated; a failing callback discards only its own effects.
    for node in snapshot.pre.iter() {
        if !node.active.load(Ordering::Acquire) {
            continue;
        }
        let field_saved = match invocation.frame.lock().snapshot_self_fields() {
            Ok(snapshot) => snapshot,
            Err(fault) => {
                invocation.record_fault(Some(node), fault);
                continue;
            }
        };
        let saved = invocation.frame.lock().clone();
        let handle = match FrameHandle::new(&invocation, HookKind::Pre, None, 1) {
            Ok(handle) => handle,
            Err(fault) => {
                invocation.record_fault(Some(node), fault);
                continue;
            }
        };
        let mut ctx = HookContext { handle };
        match call_node(node, HookKind::Pre, &mut ctx) {
            Ok(CallbackOutcome::Block) => {
                if !target.allow_block {
                    invocation.record_fault(Some(node), HookFault::BlockNotAllowed);
                    if let Some(fault) = rollback_pre(&invocation, saved, &field_saved) {
                        invocation.record_fault(Some(node), fault);
                    }
                    continue;
                }
                invocation.frame.lock().blocked = true;
                break;
            }
            Ok(CallbackOutcome::Replace(value)) => {
                let result = invocation.frame.lock().set_return(value);
                if let Err(fault) = result {
                    invocation.record_fault(Some(node), fault);
                    if let Some(fault) = rollback_pre(&invocation, saved, &field_saved) {
                        invocation.record_fault(Some(node), fault);
                    }
                    continue;
                }
            }
            Ok(CallbackOutcome::Continue) => {}
            Err(fault) => {
                invocation.record_fault(Some(node), fault);
                if let Some(fault) = rollback_pre(&invocation, saved, &field_saved) {
                    invocation.record_fault(Some(node), fault);
                }
                continue;
            }
        }
        let block_requested = invocation.frame.lock().block_requested;
        if block_requested {
            if target.allow_block {
                invocation.frame.lock().blocked = true;
                break;
            }
            invocation.record_fault(Some(node), HookFault::BlockNotAllowed);
            if let Some(fault) = rollback_pre(&invocation, saved, &field_saved) {
                invocation.record_fault(Some(node), fault);
            }
        }
    }

    let blocked = invocation.frame.lock().blocked;
    if blocked {
        let needs_value = target.return_type().is_some();
        let mut frame = invocation.frame.lock();
        if needs_value && !frame.return_replaced {
            frame.apply_neutral_return();
            drop(frame);
            invocation.record_fault(None, HookFault::MissingReturn);
        }
    } else {
        {
            let mut frame = invocation.frame.lock();
            frame.return_replaced = false;
            frame.block_requested = false;
        }
        let level = snapshot.overrides.len() as isize - 1;
        if let Err(fault) = invoke_body(&invocation, level, 1) {
            if !invocation.has_fault(&fault) {
                invocation.record_fault(None, fault.clone());
            }
            fatal = Some(fault);
            let mut frame = invocation.frame.lock();
            if target.return_type().is_some() {
                frame.apply_neutral_return();
            } else {
                frame.current_return = None;
            }
        } else if target.return_type().is_some() && !invocation.frame.lock().return_replaced {
            let fault = HookFault::MissingReturn;
            invocation.record_fault(None, fault.clone());
            fatal = Some(fault);
            invocation.frame.lock().apply_neutral_return();
        }
    }

    // Post chain: only after a successful body; failing post hooks preserve the current result.
    if fatal.is_none() {
        for node in snapshot.post.iter() {
            if !node.active.load(Ordering::Acquire) {
                continue;
            }
            let saved = invocation.frame.lock().clone();
            {
                let mut frame = invocation.frame.lock();
                frame.return_replaced = false;
                frame.block_requested = false;
            }
            let handle = match FrameHandle::new(&invocation, HookKind::Post, None, 1) {
                Ok(handle) => handle,
                Err(fault) => {
                    invocation.record_fault(Some(node), fault);
                    continue;
                }
            };
            let mut ctx = HookContext { handle };
            match call_node(node, HookKind::Post, &mut ctx) {
                Ok(CallbackOutcome::Continue) => {
                    let block_requested = invocation.frame.lock().block_requested;
                    if block_requested {
                        invocation.record_fault(Some(node), HookFault::BlockNotAllowed);
                        *invocation.frame.lock() = saved;
                        continue;
                    }
                    let mut frame = invocation.frame.lock();
                    if !frame.return_replaced {
                        frame.current_return = saved.current_return;
                        frame.return_replaced = saved.return_replaced;
                    }
                }
                Ok(CallbackOutcome::Replace(value)) => {
                    let result = invocation.frame.lock().set_return(value);
                    if let Err(fault) = result {
                        invocation.record_fault(Some(node), fault);
                        *invocation.frame.lock() = saved;
                    }
                }
                Ok(CallbackOutcome::Block) => {
                    invocation.record_fault(Some(node), HookFault::BlockNotAllowed);
                    *invocation.frame.lock() = saved;
                }
                Err(fault) => {
                    invocation.record_fault(Some(node), fault);
                    *invocation.frame.lock() = saved;
                }
            }
        }
    }

    let (frame, faults) = invocation.finish();
    DispatchOutcome {
        frame,
        faults,
        fatal,
    }
}

/// Dispatch one target invocation through the published chain snapshot.
pub fn dispatch(
    snapshot: Arc<ChainSnapshot>,
    target: &'static TargetDescriptor,
    frame: HookFrame,
    base: BaseInvoker,
) -> DispatchOutcome {
    dispatch_base(snapshot, target, frame, BaseBody::Shared(base))
}

/// Dispatch only the selected body (no pre/post chain) for a GetFunction handle invocation.
pub(crate) fn dispatch_body_only_base(
    snapshot: Arc<ChainSnapshot>,
    level: isize,
    frame: HookFrame,
    base: BaseBody,
) -> DispatchOutcome {
    let _depth = match enter_dispatch_depth() {
        Ok(guard) => guard,
        Err(fault) => {
            let mut outcome = depth_exceeded_outcome(frame);
            outcome.fatal = Some(fault);
            return outcome;
        }
    };
    let invocation = Invocation::acquire(frame.target, frame.this, snapshot, base, frame);
    let mut fatal = None;
    if let Err(fault) = invoke_body(&invocation, level, 1) {
        if !invocation.has_fault(&fault) {
            invocation.record_fault(None, fault.clone());
        }
        fatal = Some(fault);
        let mut frame = invocation.frame.lock();
        if frame.returns_value() {
            frame.apply_neutral_return();
        } else {
            frame.current_return = None;
        }
    }
    let (frame, faults) = invocation.finish();
    DispatchOutcome {
        frame,
        faults,
        fatal,
    }
}

/// Dispatch only the selected body (no pre/post chain) for a GetFunction handle invocation.
pub fn dispatch_body_only(
    snapshot: Arc<ChainSnapshot>,
    level: isize,
    frame: HookFrame,
    base: BaseInvoker,
) -> DispatchOutcome {
    dispatch_body_only_base(snapshot, level, frame, BaseBody::Shared(base))
}

/// Run one base/original body under the dispatch-depth guard, applying the neutral return on error.
fn run_base_only(
    mut frame: HookFrame,
    invoke: impl FnOnce(&mut HookFrame) -> Result<(), HookFault>,
) -> DispatchOutcome {
    let _depth = match enter_dispatch_depth() {
        Ok(guard) => guard,
        Err(fault) => {
            let mut outcome = depth_exceeded_outcome(frame);
            outcome.fatal = Some(fault);
            return outcome;
        }
    };
    let fatal = match invoke(&mut frame) {
        Ok(()) => None,
        Err(fault) => {
            if frame.returns_value() {
                frame.apply_neutral_return();
            }
            Some(fault)
        }
    };
    DispatchOutcome {
        frame,
        faults: Vec::new(),
        fatal,
    }
}

/// Invoke the base/original body once using an allocation-free base body and return the frame.
pub(crate) fn invoke_base_only_body(frame: HookFrame, base: &BaseBody) -> DispatchOutcome {
    run_base_only(frame, |frame| base.call(frame))
}

/// Invoke a borrowed closure as the base/original body; the no-mods registry fast path uses this
/// without allocating an `Arc` for the closure.
pub(crate) fn invoke_base_only_with<F>(frame: HookFrame, base: &F) -> DispatchOutcome
where
    F: Fn(&mut HookFrame) -> Result<(), HookFault>,
{
    run_base_only(frame, |frame| base(frame))
}

/// Invoke the base/original body once and return the resulting frame.
pub fn invoke_base_only(frame: HookFrame, base: BaseInvoker) -> DispatchOutcome {
    invoke_base_only_body(frame, &BaseBody::Shared(base))
}
