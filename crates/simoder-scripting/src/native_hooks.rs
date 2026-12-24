//! Native engine-seam hooks host contract for script VMs (TS/JS) plus the per-thread callback
//! frame stack shared by every language binding.
//!
//! The hook registry and target catalogue live in the loader crate; this module defines the
//! language-neutral seam between a script VM and that host so TS/JS authoring mods can use the
//! same target names and call semantics as Luau `api.hooks` without depending on loader crates.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::types::ModIdentity;

/// Callback stage of one native seam hook invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeamHookKind {
    /// Runs before the selected body; may mutate args/self, set a fallback or block.
    Pre,
    /// Runs after a successful body; may read or replace the current return.
    Post,
    /// Replaces the selected body while keeping pre/post hooks.
    Override,
}

impl SeamHookKind {
    /// Stable lower-case name used in script diagnostics and record metadata.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pre => "pre",
            Self::Post => "post",
            Self::Override => "override",
        }
    }
}

/// One typed value crossing the script/host hook boundary.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SeamHookValue {
    /// Signed 32-bit integer.
    I32(i32),
    /// Unsigned 32-bit integer.
    U32(u32),
    /// IEEE-754 single precision float.
    F32(f32),
    /// IEEE-754 double precision float.
    F64(f64),
    /// Unsigned 64-bit integer (carried as `{ low, high }` in JavaScript).
    U64(u64),
    /// Opaque native pointer value.
    Ptr(u64),
}

impl SeamHookValue {
    /// Convert to a script float when the representation is numeric. Pointer values are opaque
    /// tokens and never convert to a number.
    pub fn as_f64(self) -> Option<f64> {
        match self {
            Self::I32(value) => Some(f64::from(value)),
            Self::U32(value) => Some(f64::from(value)),
            Self::F32(value) => Some(f64::from(value)),
            Self::F64(value) => Some(value),
            Self::U64(value) => Some(value as f64),
            Self::Ptr(_) => None,
        }
    }
}

/// One declared target argument in a target descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeamArgInfo {
    /// Declared argument name (positional names may be RE-pending).
    pub name: String,
    /// Closed value type name (`i32`, `u32`, `f32`, `f64`, `u64`, `ptr`).
    pub ty: String,
    /// Access mode name (`ro` or `rw`).
    pub access: String,
    /// Whether the semantic name/type is still reverse-engineering pending.
    pub re_pending: bool,
}

/// One declared self field in a target descriptor's partial class layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeamFieldInfo {
    /// Field name accepted by `self.getField`/`self.setField`.
    pub name: String,
    /// Byte offset inside the receiver object.
    pub offset: u32,
    /// Closed field type name.
    pub ty: String,
    /// Access mode name (`ro` or `rw`).
    pub access: String,
}

/// Mod-facing ABI/policy metadata for one hookable target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeamTargetInfo {
    /// Canonical target id.
    pub id: String,
    /// Accepted legacy seam and alternative names.
    pub aliases: Vec<String>,
    /// Stable domain name.
    pub domain: String,
    /// Verified class name when known.
    pub class: Option<String>,
    /// Method or function name.
    pub method: String,
    /// Build-pinned seam identity.
    pub seam: String,
    /// Native installation shape name.
    pub install_kind: String,
    /// Availability name (`hookable` or `loaderonly`).
    pub availability: String,
    /// Base policy name (`fixedbase` or `overridable`).
    pub base_policy: String,
    /// Verified calling convention name.
    pub convention: String,
    /// Whether a pre hook may block the body.
    pub allow_block: bool,
    /// Whether the target carries an implicit receiver argument.
    pub has_implicit_this: bool,
    /// Return shape name (`void`, or the value type name).
    pub return_type: String,
    /// Stack bytes popped by the callee.
    pub stack_pop: u16,
    /// Short engineering note.
    pub note: String,
    /// Declared positional arguments.
    pub args: Vec<SeamArgInfo>,
    /// Declared layout class name when a partial layout is verified.
    pub layout_class: Option<String>,
    /// Declared self fields when a partial layout is verified.
    pub fields: Option<Vec<SeamFieldInfo>>,
}

/// Frozen record describing one registered hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeamHookRecord {
    /// Stable hook id.
    pub id: u64,
    /// Canonical target id, or `None` for loader-only patch records.
    pub target: Option<String>,
    /// Build-pinned seam identity.
    pub seam: String,
    /// Hook kind name (`pre`, `post`, `override`, `data`, `patch`, `base`).
    pub kind: String,
    /// Per-owner uniqueness key.
    pub key: String,
    /// Ordering priority.
    pub priority: i32,
    /// Registration sequence number.
    pub order: u64,
    /// Owning mod id.
    pub owner: String,
    /// Owning mod generation.
    pub generation: u64,
    /// Owner origin name (`loader`, `base`, `script`, `native`).
    pub origin: String,
    /// Lifecycle state name (`declared`, `installed`, `bootstrap`).
    pub state: String,
    /// Whether the record currently participates in dispatch.
    pub active: bool,
}

/// Ordered view of one target's hook chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeamTargetInspection {
    /// Canonical target id.
    pub target: String,
    /// Active override winner hook id, when an override is active.
    pub winner: Option<u64>,
    /// Pre hooks in execution order.
    pub pre: Vec<SeamHookRecord>,
    /// Post hooks in execution order.
    pub post: Vec<SeamHookRecord>,
    /// Override candidates in execution order.
    pub overrides: Vec<SeamHookRecord>,
    /// Data leases owned on the target.
    pub data: Vec<SeamHookRecord>,
    /// Fixed loader base node when present.
    pub base: Option<SeamHookRecord>,
}

/// Per-invocation frame access handed to a script hook callback.
///
/// All methods address the current thread's innermost invocation frame. Errors are human-readable
/// strings that language bindings surface as script exceptions.
pub trait SeamHookFrame: Send + Sync {
    /// Callback stage owning this frame.
    fn kind(&self) -> SeamHookKind;
    /// Canonical target id being invoked.
    fn target_id(&self) -> String;
    /// Whether the target carries a verified self layout or non-zero receiver.
    fn has_self(&self) -> bool;
    /// Whether `name` is a declared self field in the target's verified layout.
    fn has_field(&self, name: &str) -> bool;
    /// Whether the target returns a value.
    fn returns_value(&self) -> bool;
    /// Number of declared positional arguments.
    fn arg_count(&self) -> usize;
    /// Declared argument name at `index`.
    fn arg_name(&self, index: usize) -> Option<&'static str>;
    /// Declared argument index for `name`.
    fn arg_index(&self, name: &str) -> Option<usize>;
    /// Declared argument access mode name (`ro` or `rw`).
    fn arg_access(&self, index: usize) -> Option<&'static str>;
    /// Read one positional argument by zero-based index.
    fn get_arg(&self, index: usize) -> Result<SeamHookValue, String>;
    /// Replace one positional argument by zero-based index.
    fn set_arg(&self, index: usize, value: SeamHookValue) -> Result<(), String>;
    /// Read the current return/fallback value.
    fn get_return(&self) -> Result<Option<SeamHookValue>, String>;
    /// Replace the current return/fallback value.
    fn set_return(&self, value: SeamHookValue) -> Result<(), String>;
    /// Request blocking the body (pre hooks on blockable targets only).
    fn block(&self) -> Result<(), String>;
    /// Invoke the next lower override or the base/original body (override only).
    fn next(&self) -> Result<Option<SeamHookValue>, String>;
    /// Read a named self field from the live receiver.
    fn get_field(&self, name: &str) -> Result<SeamHookValue, String>;
    /// Write a named self field on the live receiver.
    fn set_field(&self, name: &str, value: SeamHookValue) -> Result<(), String>;
}

/// Script-side callback registered with the host seam-hook registry.
pub trait SeamHookCallback: Send + Sync {
    /// Execute the callback with the active frame already pushed onto the thread-local stack.
    fn invoke(&self, frame: Arc<dyn SeamHookFrame>) -> Result<(), String>;
}

/// Host-owned native seam-hook registry exposed to script VMs.
pub trait SeamHooksHost: Send + Sync {
    /// List canonical hookable target ids in catalogue order.
    fn targets(&self) -> Vec<String>;
    /// Describe one target or accepted alias/legacy seam.
    fn describe(&self, target: &str) -> Result<SeamTargetInfo, String>;
    /// Whether the owning module for a target/seam is loaded and verified.
    fn is_ready(&self, target_or_seam: &str) -> Result<bool, String>;
    /// Register a pre hook owned by `owner`.
    fn pre(
        &self,
        owner: &ModIdentity,
        target: &str,
        key: &str,
        priority: i32,
        callback: Arc<dyn SeamHookCallback>,
    ) -> Result<SeamHookRecord, String>;
    /// Register a post hook owned by `owner`.
    fn post(
        &self,
        owner: &ModIdentity,
        target: &str,
        key: &str,
        priority: i32,
        callback: Arc<dyn SeamHookCallback>,
    ) -> Result<SeamHookRecord, String>;
    /// Register an override candidate owned by `owner`.
    fn override_hook(
        &self,
        owner: &ModIdentity,
        target: &str,
        key: &str,
        priority: i32,
        callback: Arc<dyn SeamHookCallback>,
    ) -> Result<SeamHookRecord, String>;
    /// Remove one hook owned by `owner`.
    fn remove(&self, owner: &ModIdentity, id: u64) -> Result<(), String>;
    /// List registered hook records, optionally filtered to one target.
    fn list(&self, target: Option<&str>) -> Result<Vec<SeamHookRecord>, String>;
    /// Inspect one target's ordered chain.
    fn inspect(&self, target: &str) -> Result<SeamTargetInspection, String>;
    /// Obtain a checked, revision-pinned `GetFunction` handle bypassing pre/post.
    fn get_function(&self, owner: &ModIdentity, target: &str) -> Result<u64, String>;
    /// Invoke a previously acquired `GetFunction` handle with a positional argument list.
    fn invoke_function(
        &self,
        owner: &ModIdentity,
        handle: u64,
        args: &[SeamHookValue],
    ) -> Result<Option<SeamHookValue>, String>;
    /// Remove every generation owned by `mod_id` and release its function handles.
    fn uninstall_owner(&self, mod_id: &str);
    /// Remove or hand back one generation's registrations.
    fn uninstall_generation(&self, mod_id: &str, generation: u64);
}

thread_local! {
    static ACTIVE_SEAM_FRAMES: RefCell<Vec<(u64, Arc<dyn SeamHookFrame>)>> = const { RefCell::new(Vec::new()) };
}

/// Process-unique invocation token assigned to each pushed frame. Language bindings capture this
/// token when they build an opaque `self` handle and re-check it against the active frame on every
/// access, so a handle retained after its callback returns is rejected even inside a later
/// callback on the same thread.
static NEXT_FRAME_TOKEN: AtomicU64 = AtomicU64::new(1);

/// Guard that keeps one frame on the current thread's active-frame stack.
pub struct SeamFrameGuard;

impl Drop for SeamFrameGuard {
    fn drop(&mut self) {
        ACTIVE_SEAM_FRAMES.with(|frames| {
            frames.borrow_mut().pop();
        });
    }
}

/// Push `frame` as the innermost active invocation frame on this thread.
pub fn push_seam_frame(frame: Arc<dyn SeamHookFrame>) -> SeamFrameGuard {
    let token = NEXT_FRAME_TOKEN.fetch_add(1, Ordering::Relaxed);
    ACTIVE_SEAM_FRAMES.with(|frames| frames.borrow_mut().push((token, frame)));
    SeamFrameGuard
}

/// Return the innermost active invocation frame on this thread, if any.
pub fn current_seam_frame() -> Option<Arc<dyn SeamHookFrame>> {
    ACTIVE_SEAM_FRAMES.with(|frames| frames.borrow().last().map(|(_, frame)| Arc::clone(frame)))
}

/// Return the innermost active invocation frame and its invocation-scoped opaque token.
///
/// Bindings use the token to revoke `self` handles built for an earlier callback; the raw
/// receiver address is never exposed through this API.
pub fn current_seam_frame_with_token() -> Option<(u64, Arc<dyn SeamHookFrame>)> {
    ACTIVE_SEAM_FRAMES.with(|frames| {
        frames
            .borrow()
            .last()
            .map(|(token, frame)| (*token, Arc::clone(frame)))
    })
}

/// Require an active invocation frame or return a script-facing error string.
pub fn require_seam_frame() -> Result<Arc<dyn SeamHookFrame>, String> {
    current_seam_frame().ok_or_else(|| "hook helper called outside an active hook callback".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_stack_pops_on_guard_drop() {
        assert!(current_seam_frame().is_none());
        assert!(current_seam_frame_with_token().is_none());
        let outer = Arc::new(TestFrame { tag: 1 });
        let inner = Arc::new(TestFrame { tag: 2 });
        let _guard = push_seam_frame(outer);
        let outer_token = current_seam_frame_with_token().unwrap().0;
        assert_eq!(require_seam_frame().unwrap().target_id(), "test.1");
        {
            let _inner_guard = push_seam_frame(inner);
            let inner_token = current_seam_frame_with_token().unwrap().0;
            assert_ne!(outer_token, inner_token);
            assert_eq!(require_seam_frame().unwrap().target_id(), "test.2");
        }
        assert_eq!(current_seam_frame_with_token().unwrap().0, outer_token);
        assert_eq!(require_seam_frame().unwrap().target_id(), "test.1");
    }

    struct TestFrame {
        tag: u64,
    }

    impl SeamHookFrame for TestFrame {
        fn kind(&self) -> SeamHookKind {
            SeamHookKind::Pre
        }
        fn target_id(&self) -> String {
            format!("test.{}", self.tag)
        }
        fn has_self(&self) -> bool {
            false
        }
        fn has_field(&self, _: &str) -> bool {
            false
        }
        fn returns_value(&self) -> bool {
            false
        }
        fn arg_count(&self) -> usize {
            0
        }
        fn arg_name(&self, _: usize) -> Option<&'static str> {
            None
        }
        fn arg_index(&self, _: &str) -> Option<usize> {
            None
        }
        fn arg_access(&self, _: usize) -> Option<&'static str> {
            None
        }
        fn get_arg(&self, _: usize) -> Result<SeamHookValue, String> {
            Err("none".into())
        }
        fn set_arg(&self, _: usize, _: SeamHookValue) -> Result<(), String> {
            Err("none".into())
        }
        fn get_return(&self) -> Result<Option<SeamHookValue>, String> {
            Ok(None)
        }
        fn set_return(&self, _: SeamHookValue) -> Result<(), String> {
            Ok(())
        }
        fn block(&self) -> Result<(), String> {
            Ok(())
        }
        fn next(&self) -> Result<Option<SeamHookValue>, String> {
            Ok(None)
        }
        fn get_field(&self, _: &str) -> Result<SeamHookValue, String> {
            Err("none".into())
        }
        fn set_field(&self, _: &str, _: SeamHookValue) -> Result<(), String> {
            Err("none".into())
        }
    }
}
