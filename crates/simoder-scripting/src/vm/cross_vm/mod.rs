//! Generational cross-VM proxy arena backing `simoder.proxy` and cross-mod interface arguments.
//!
//! The earlier speculative multi-VM hook coordinator (`CrossVmHookHub`) was removed as unwired,
//! duplicated host hook policy (audit BND-06): hook ordering, chain policy and body selection stay
//! in the host hook registry and Simoder-Base, not in a second in-crate coordinator. The
//! generational [`ProxyArena`] and JSON-to-Luau conversion remain because `ScriptScheduler` and the
//! settings VM use them directly.

pub mod proxy;

pub use proxy::{ProxyArena, json_to_lua_value};
