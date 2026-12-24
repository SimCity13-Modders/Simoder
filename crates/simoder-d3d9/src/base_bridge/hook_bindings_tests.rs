//! Tests for the Base bridge hook bindings and hook-host staging/live gating.

use std::sync::{Arc, Weak};

use mlua::Lua;
use parking_lot::Mutex;

use super::super::EngineOwner;
use super::*;
use crate::hooks::targets::ids;
use crate::hooks::{HookFrame, NativeValue};

fn expose(lua: &Lua, name: &str, owner: EngineOwner, host: HookHost) {
    if !matches!(host, HookHost::Staging) {
        // A live capability is gated on the loader batch; tests stand in for the loader.
        crate::hooks::mark_bootstrap_ready();
    }
    let api = build_hooks_api(lua, owner, host).expect("api");
    lua.globals().set(name, api).expect("expose");
}

fn live() -> HookHost {
    HookHost::Live {
        draft: Arc::new(Mutex::new(None)),
        lua: Weak::new(),
    }
}

fn owner(generation: u64) -> EngineOwner {
    EngineOwner::Mod("test.hooks.own".to_owned(), generation)
}

fn reset_global() {
    let _ = crate::hooks::global_hook_registry().uninstall_owner("test.hooks.own");
    let _ = crate::hooks::global_hook_registry().uninstall_owner("test.hooks.other");
}

#[test]
fn staging_validates_against_a_private_registry() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    reset_global();
    let lua = Lua::new();
    expose(&lua, "hooks", owner(1), HookHost::Staging);
    let id = lua
        .load(
            r#"local record = hooks.install({ seam = "zoningGridInit", kind = "post" })
                   assert(record.state == "declared", record.state)
                   assert(record.target == "cZoningGrid.Init")
                   assert(#hooks.list() == 1)
                   return record.id"#,
        )
        .eval::<u64>()
        .expect("staging install validates");
    lua.load(format!("hooks.remove({id})"))
        .exec()
        .expect("staging remove");
    assert_eq!(
        crate::hooks::global_hook_registry().len(),
        0,
        "staging must not touch the process registry"
    );
}

#[test]
fn live_capability_freezes_during_draft_and_accepts_after() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    reset_global();
    let lua = Lua::new();
    let draft: super::super::ReloadDraftSlot = Arc::new(Mutex::new(Some(
        super::super::ModReloadDraft::new("test.hooks.own", 2),
    )));
    expose(
        &lua,
        "hooks",
        owner(2),
        HookHost::Live {
            draft: draft.clone(),
            lua: Weak::new(),
        },
    );
    let frozen = lua
        .load(r#"hooks.install({ seam = "zoningGridInit", kind = "post" })"#)
        .exec()
        .unwrap_err();
    assert!(frozen.to_string().contains("frozen"), "{frozen}");
    let remove = lua.load("hooks.remove(1)").exec().unwrap_err();
    assert!(remove.to_string().contains("frozen"), "{remove}");
    assert_eq!(crate::hooks::global_hook_registry().len(), 0);

    *draft.lock() = None;
    let id = lua
        .load(r#"return hooks.install({ seam = "zoningGridInit", kind = "post" }).id"#)
        .eval::<u64>()
        .expect("install after the draft closed");
    lua.load(format!("hooks.remove({id})"))
        .exec()
        .expect("remove after the draft closed");
    assert_eq!(crate::hooks::global_hook_registry().len(), 0);
}

#[test]
fn live_mod_declares_lists_and_removes_its_hook() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    reset_global();
    let lua = Lua::new();
    expose(&lua, "hooks", owner(1), live());
    let id = lua
        .load(
            r#"local record = hooks.install({ seam = "zoningGridInit", kind = "post" })
                   assert(record.state == "declared", record.state)
                   assert(record.owner == "test.hooks.own", record.owner)
                   assert(record.generation == 1)
                   local listed = hooks.list()
                   assert(#listed == 1)
                   assert(listed[1].id == record.id)
                   return record.id"#,
        )
        .eval::<u64>()
        .expect("install");
    assert_eq!(crate::hooks::global_hook_registry().len(), 1);
    lua.load(format!("hooks.remove({id})"))
        .exec()
        .expect("remove");
    assert_eq!(crate::hooks::global_hook_registry().len(), 0);
}

#[test]
fn call_site_seam_and_unknown_kind_are_refused() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    reset_global();
    let lua = Lua::new();
    expose(&lua, "hooks", owner(1), live());
    let seam_error = lua
        .load(r#"hooks.install({ seam = "stampHalf", kind = "post" })"#)
        .exec()
        .unwrap_err();
    assert!(
        seam_error.to_string().contains("not installable"),
        "{seam_error}"
    );
    let kind_error = lua
        .load(r#"hooks.install({ seam = "zoningGridInit", kind = "override" })"#)
        .exec()
        .unwrap_err();
    assert!(
        kind_error.to_string().contains("not supported"),
        "{kind_error}"
    );
    let name_error = lua
        .load(r#"hooks.install({ seam = "notASeam", kind = "post" })"#)
        .exec()
        .unwrap_err();
    assert!(
        name_error.to_string().contains("unknown seam"),
        "{name_error}"
    );
    assert_eq!(crate::hooks::global_hook_registry().len(), 0);
}

#[test]
fn another_mod_cannot_remove_a_hook() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    reset_global();
    let lua = Lua::new();
    expose(&lua, "owner", owner(1), live());
    expose(
        &lua,
        "intruder",
        EngineOwner::Mod("test.hooks.intruder".to_owned(), 1),
        live(),
    );
    let id = lua
        .load(r#"return owner.install({ seam = "zoningGridPointQuery", kind = "pre" }).id"#)
        .eval::<u64>()
        .expect("install");
    let error = lua
        .load(format!("intruder.remove({id})"))
        .exec()
        .unwrap_err();
    assert!(error.to_string().contains("owned by"), "{error}");
    assert_eq!(crate::hooks::global_hook_registry().len(), 1);
    lua.load(format!("owner.remove({id})"))
        .exec()
        .expect("cleanup");
    assert_eq!(crate::hooks::global_hook_registry().len(), 0);
}

#[test]
fn traffic_entry_seam_is_accepted_and_call_site_is_refused() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    reset_global();
    let lua = Lua::new();
    expose(&lua, "hooks", owner(1), live());
    let id = lua
        .load(r#"return hooks.install({ seam = "trafficEntryLaneChoice", kind = "post" }).id"#)
        .eval::<u64>()
        .expect("traffic entry seam");
    let non_entry = lua
        .load(r#"hooks.install({ seam = "trafficCarPrepassSerial", kind = "pre" })"#)
        .exec()
        .unwrap_err();
    assert!(
        non_entry.to_string().contains("not installable"),
        "{non_entry}"
    );
    lua.load(format!("hooks.remove({id})"))
        .exec()
        .expect("cleanup");
    assert_eq!(crate::hooks::global_hook_registry().len(), 0);
}

#[test]
fn pointer_slot_override_and_data_slot_read_write_work_in_staging() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    reset_global();
    let lua = Lua::new();
    expose(&lua, "hooks", owner(1), HookHost::Staging);
    lua.load(
        r#"
            assert(hooks.isReady("clockEaWebKitTimeCallbackSlot") == true)
            local cb = hooks.install({
                seam = "clockEaWebKitTimeCallbackSlot",
                kind = "override",
                handler = function() return 123.5 end,
            })
            assert(cb.kind == "override")
            assert(hooks.ensure(cb.id) == false)

            local data = hooks.install({
                seam = "clockEaWebKitLastTime",
                kind = "data",
            })
            assert(data.kind == "data")
            assert(hooks.read(data.id) == 0)
            hooks.write(data.id, 42.25)
            assert(hooks.read(data.id) == 42.25)

            hooks.remove(cb.id)
            hooks.remove(data.id)
            "#,
    )
    .exec()
    .expect("staging pointer/data slot ops");

    assert!(
        lua.load(r#"hooks.install({ seam = "clockEaWebKitTimeCallbackSlot", kind = "override" })"#)
            .exec()
            .is_err()
    );
    let data_id = lua
        .load(r#"return hooks.install({ seam = "clockEaWebKitLastTime", kind = "data" }).id"#)
        .eval::<u64>()
        .expect("reinstall data");
    assert!(
        lua.load(format!("hooks.write({data_id}, 0/0)"))
            .exec()
            .is_err()
    );
}

#[test]
fn multi_owner_callbacks_mutate_args_and_return_with_per_thread_helpers() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    reset_global();
    let lua_arc = Arc::new(Mutex::new(Lua::new()));
    {
        let lua = lua_arc.lock();
        let host = HookHost::Live {
            draft: Arc::new(Mutex::new(None)),
            lua: Arc::downgrade(&lua_arc),
        };
        crate::hooks::mark_bootstrap_ready();
        let hooks = build_hooks_api(&lua, owner(1), host).expect("api");
        lua.globals().set("hooks", hooks).expect("set hooks");
        lua.load(
            r#"
                hooks.pre("trafficEntryLaneChoice", "first", function(self, a, b, c)
                    hooks.setArg(1, a + 10)
                    return 7
                end)
                hooks.pre("trafficEntryLaneChoice", "second", function(self, a, b, c)
                    assert(hooks.getArg(1) == 11)
                    hooks.setArg("arg1", b + 100)
                end)
                hooks.post("trafficEntryLaneChoice", "bump", function(self, a, b, c)
                    assert(hooks.getReturn() == 1234)
                    return hooks.getReturn() + 1
                end)
                hooks.post("trafficEntryLaneChoice", "observe", function(self, a, b, c)
                    assert(hooks.getReturn() == 1235)
                    return 4321
                end)
                "#,
        )
        .exec()
        .expect("register callbacks");
    }
    let target = crate::hooks::target_descriptor(ids::TRAFFIC_ENTRY_LANE_CHOICE).expect("target");
    let frame = HookFrame::new(
        target,
        0,
        vec![
            NativeValue::U32(1),
            NativeValue::U32(2),
            NativeValue::U32(3),
        ],
    )
    .expect("frame");
    let outcome = crate::hooks::global_hook_registry().dispatch_with(
        ids::TRAFFIC_ENTRY_LANE_CHOICE,
        frame,
        |frame: &mut HookFrame| {
            assert_eq!(frame.arg(0), Ok(NativeValue::U32(11)));
            assert_eq!(frame.arg(1), Ok(NativeValue::U32(102)));
            frame.set_body_return(NativeValue::U32(1234))
        },
    );
    assert!(outcome.fatal.is_none(), "{:?}", outcome.fatal);
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(4321)));
    reset_global();
}

#[test]
fn superblt_aliases_override_next_and_get_function_work() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    reset_global();
    let invoker: crate::hooks::BaseInvoker = Arc::new(
        |frame: &mut HookFrame| -> Result<(), crate::hooks::HookFault> {
            let NativeValue::U32(a) = frame.arg(0)? else {
                unreachable!()
            };
            let NativeValue::U32(b) = frame.arg(1)? else {
                unreachable!()
            };
            let NativeValue::U32(c) = frame.arg(2)? else {
                unreachable!()
            };
            frame.set_body_return(NativeValue::U32(a + b + c))
        },
    );
    crate::hooks::global_hook_registry().set_base_invoker(ids::TRAFFIC_ENTRY_LANE_CHOICE, invoker);
    let lua_arc = Arc::new(Mutex::new(Lua::new()));
    {
        let lua = lua_arc.lock();
        let host = HookHost::Live {
            draft: Arc::new(Mutex::new(None)),
            lua: Arc::downgrade(&lua_arc),
        };
        crate::hooks::mark_bootstrap_ready();
        let hooks = build_hooks_api(&lua, owner(1), host).expect("api");
        lua.globals().set("hooks", hooks).expect("set hooks");
        lua.load(
            r#"
                hooks.PreHook("trafficEntryLaneChoice", "p", function(self, a, b, c)
                    hooks.setArg(2, b + 1)
                end)
                hooks.OverrideFunction("trafficEntryLaneChoice", function(self, a, b, c)
                    return hooks.next() + 10
                end)
                hooks.PostHook("trafficEntryLaneChoice", "post", function(self, a, b, c)
                    local current = hooks.GetReturn()
                    assert(current == 17, "post sees override result: " .. tostring(current))
                    return current + 1
                end)
                "#,
        )
        .exec()
        .expect("register SuperBLT-alias callbacks");
    }
    let outcome = crate::hooks::global_hook_registry().dispatch_with(
        ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookFrame::new(
            crate::hooks::target_descriptor(ids::TRAFFIC_ENTRY_LANE_CHOICE).expect("target"),
            0,
            vec![
                NativeValue::U32(1),
                NativeValue::U32(2),
                NativeValue::U32(3),
            ],
        )
        .expect("frame"),
        |frame: &mut HookFrame| {
            let NativeValue::U32(a) = frame.arg(0)? else {
                unreachable!()
            };
            let NativeValue::U32(b) = frame.arg(1)? else {
                unreachable!()
            };
            let NativeValue::U32(c) = frame.arg(2)? else {
                unreachable!()
            };
            frame.set_body_return(NativeValue::U32(a + b + c))
        },
    );
    assert!(outcome.fatal.is_none(), "{:?}", outcome.fatal);
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(18)));
    reset_global();
}

#[test]
fn self_field_handle_reads_and_writes_named_fields_through_luau() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    reset_global();
    let mut buffer = vec![0u8; 0x800];
    buffer[0x708..0x70C].copy_from_slice(&1.5f32.to_ne_bytes());
    let receiver = buffer.as_ptr() as usize;
    let lua_arc = Arc::new(Mutex::new(Lua::new()));
    {
        let lua = lua_arc.lock();
        let host = HookHost::Live {
            draft: Arc::new(Mutex::new(None)),
            lua: Arc::downgrade(&lua_arc),
        };
        crate::hooks::mark_bootstrap_ready();
        let hooks = build_hooks_api(&lua, owner(1), host).expect("api");
        lua.globals().set("hooks", hooks).expect("set hooks");
        lua.load(
            r#"
                hooks.PreHook("zoningGridShutdown", "fields", function(self)
                    assert(self.originX == 1.5, "originX read: " .. tostring(self.originX))
                    self.originX = 2.5
                    assert(self.getField("originX") == 2.5)
                    assert(self.getField("originZ") == 0.0)
                end)
                "#,
        )
        .exec()
        .expect("register self-field callback");
    }
    let observed = Arc::new(Mutex::new(None::<NativeValue>));
    let seen = Arc::clone(&observed);
    let target = crate::hooks::target_descriptor(ids::ZONING_GRID_SHUTDOWN).expect("target");
    let outcome = crate::hooks::global_hook_registry().dispatch_with(
        ids::ZONING_GRID_SHUTDOWN,
        HookFrame::new(target, receiver, vec![]).expect("frame"),
        move |frame: &mut HookFrame| {
            *seen.lock() = Some(frame.get_field("originX").expect("originX after write"));
            Ok(())
        },
    );
    assert!(outcome.fatal.is_none(), "{:?}", outcome.fatal);
    assert_eq!(*observed.lock(), Some(NativeValue::F32(2.5)));
    reset_global();
}

#[test]
fn get_function_requires_live_self_and_refuses_pointer_arguments() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    reset_global();
    let invoker: crate::hooks::BaseInvoker = Arc::new(
        |frame: &mut HookFrame| -> Result<(), crate::hooks::HookFault> {
            let NativeValue::U32(a) = frame.arg(0)? else {
                unreachable!()
            };
            let NativeValue::U32(b) = frame.arg(1)? else {
                unreachable!()
            };
            let NativeValue::U32(c) = frame.arg(2)? else {
                unreachable!()
            };
            frame.set_body_return(NativeValue::U32(a + b + c))
        },
    );
    crate::hooks::global_hook_registry().set_base_invoker(ids::TRAFFIC_ENTRY_LANE_CHOICE, invoker);
    let point_invoker: crate::hooks::BaseInvoker = Arc::new(
        |frame: &mut HookFrame| -> Result<(), crate::hooks::HookFault> {
            frame.set_body_return(NativeValue::U32(0))
        },
    );
    crate::hooks::global_hook_registry()
        .set_base_invoker(ids::ZONING_GRID_POINT_QUERY, point_invoker);
    let lua_arc = Arc::new(Mutex::new(Lua::new()));
    {
        let lua = lua_arc.lock();
        let host = HookHost::Live {
            draft: Arc::new(Mutex::new(None)),
            lua: Arc::downgrade(&lua_arc),
        };
        crate::hooks::mark_bootstrap_ready();
        let hooks = build_hooks_api(&lua, owner(1), host).expect("api");
        lua.globals().set("hooks", hooks).expect("set hooks");
        lua.load(
            r#"
                base = hooks.GetFunction("trafficEntryLaneChoice")
                assert(not pcall(function() return base(0, 1, 2, 3) end), "raw integer self must be rejected")
                assert(not pcall(function() return base(0x41414141, 1, 2, 3) end), "raw address self must be rejected")
                assert(not pcall(function() return base({ __simoder_live_self = "123" }, 1, 2, 3) end), "forged self token must be rejected")
                captured = nil
                hooks.PreHook("trafficEntryLaneChoice", "capture", function(self, a, b, c)
                    captured = self
                    local inner = hooks.GetFunction("trafficEntryLaneChoice")
                    assert(inner(self, a, b, c) == a + b + c, "live self token invokes base")
                end)
                hooks.PreHook("zoningGridPointQuery", "pointer", function(self, ptr, count, out)
                    assert(type(ptr) == "table", "pointer argument must be opaque, got " .. type(ptr))
                    assert(type(count) == "number", "u32 argument stays numeric")
                    assert(type(out) == "table", "second pointer is opaque")
                    assert(not pcall(function() hooks.setArg(1, 1) end), "pointer argument is read-only")
                    local pbase = hooks.GetFunction("zoningGridPointQuery")
                    assert(not pcall(function() return pbase(self, ptr, count, out) end), "opaque pointer cannot be passed to GetFunction")
                    assert(not pcall(function() return pbase(self, { type = "ptr" }, count, { type = "ptr" }) end), "fabricated pointer table cannot be passed to GetFunction")
                end)
                "#,
        )
        .exec()
        .expect("register negative-test callbacks");
    }
    let outcome = crate::hooks::global_hook_registry().dispatch_with(
        ids::TRAFFIC_ENTRY_LANE_CHOICE,
        HookFrame::new(
            crate::hooks::target_descriptor(ids::TRAFFIC_ENTRY_LANE_CHOICE).expect("target"),
            0x1000,
            vec![
                NativeValue::U32(1),
                NativeValue::U32(2),
                NativeValue::U32(3),
            ],
        )
        .expect("frame"),
        |frame: &mut HookFrame| {
            let NativeValue::U32(a) = frame.arg(0)? else {
                unreachable!()
            };
            let NativeValue::U32(b) = frame.arg(1)? else {
                unreachable!()
            };
            let NativeValue::U32(c) = frame.arg(2)? else {
                unreachable!()
            };
            frame.set_body_return(NativeValue::U32(a + b + c))
        },
    );
    assert!(outcome.fatal.is_none(), "{:?}", outcome.fatal);
    assert_eq!(outcome.frame.get_return(), Some(NativeValue::U32(6)));

    let buffer = vec![0u8; 0x800];
    let receiver = buffer.as_ptr() as usize;
    let outcome = crate::hooks::global_hook_registry().dispatch_with(
        ids::ZONING_GRID_POINT_QUERY,
        HookFrame::new(
            crate::hooks::target_descriptor(ids::ZONING_GRID_POINT_QUERY).expect("target"),
            receiver,
            vec![
                NativeValue::Ptr(0x1234),
                NativeValue::U32(1),
                NativeValue::Ptr(0x5678),
            ],
        )
        .expect("frame"),
        |frame: &mut HookFrame| frame.set_body_return(NativeValue::U32(0)),
    );
    assert!(outcome.fatal.is_none(), "{:?}", outcome.fatal);

    let lua = lua_arc.lock();
    lua.load(
        r#"
            assert(captured ~= nil, "pre callback captured self")
            assert(not pcall(function() return base(captured, 1, 2, 3) end), "expired self token must be rejected after callback")
        "#,
    )
    .exec()
    .expect("expired self handle rejected");
    drop(lua);
    reset_global();
}

#[test]
fn retained_self_handle_is_revoked_after_callback_returns() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    reset_global();
    let mut buffer = vec![0u8; 0x800];
    buffer[0x708..0x70C].copy_from_slice(&1.5f32.to_ne_bytes());
    let receiver = buffer.as_ptr() as usize;
    let lua_arc = Arc::new(Mutex::new(Lua::new()));
    {
        let lua = lua_arc.lock();
        let host = HookHost::Live {
            draft: Arc::new(Mutex::new(None)),
            lua: Arc::downgrade(&lua_arc),
        };
        crate::hooks::mark_bootstrap_ready();
        let hooks = build_hooks_api(&lua, owner(1), host).expect("api");
        lua.globals().set("hooks", hooks).expect("set hooks");
        lua.load(
            r#"
                hooks.PreHook("zoningGridShutdown", "save-pre", function(self)
                    saved_pre = self
                    self.originX = 2.5
                end)
                hooks.PostHook("zoningGridShutdown", "save-post", function(self)
                    saved_post = self
                end)
                "#,
        )
        .exec()
        .expect("register self save hooks");
    }
    let outcome = crate::hooks::global_hook_registry().dispatch_with(
        ids::ZONING_GRID_SHUTDOWN,
        HookFrame::new(
            crate::hooks::target_descriptor(ids::ZONING_GRID_SHUTDOWN).expect("target"),
            receiver,
            Vec::new(),
        )
        .expect("frame"),
        |_frame: &mut HookFrame| Ok(()),
    );
    assert!(outcome.fatal.is_none(), "{:?}", outcome.fatal);
    let stored = f32::from_ne_bytes(buffer[0x708..0x70C].try_into().unwrap());
    assert_eq!(stored, 2.5, "pre write during callback was applied");

    let lua = lua_arc.lock();
    lua.load(
        r#"
            assert(saved_pre ~= nil and saved_post ~= nil, "callbacks captured self")
            local ok, _ = pcall(function() return saved_pre.originX end)
            assert(not ok, "retained pre self read after callback must fail")
            ok = pcall(function() saved_pre.originX = 9.0 end)
            assert(not ok, "retained pre self write after callback must fail")
            ok = pcall(function() return saved_pre.getField("originX") end)
            assert(not ok, "retained pre self getField after callback must fail")
            ok = pcall(function() saved_post.originX = 9.0 end)
            assert(not ok, "retained post self write after callback must fail")
        "#,
    )
    .exec()
    .expect("retained self handles are revoked");
    drop(lua);
    let after = f32::from_ne_bytes(buffer[0x708..0x70C].try_into().unwrap());
    assert_eq!(after, 2.5, "revoked writes did not reach native memory");
    reset_global();
}
#[test]
fn registration_options_reject_malformed_or_duplicate_values() {
    let _guard = crate::hooks_native::NATIVE_HOOKS_TEST_LOCK.lock();
    reset_global();
    let lua = Lua::new();
    expose(&lua, "hooks", owner(1), live());
    lua.load(
        r#"
            local function expect_error(label, fn)
                local ok, err = pcall(fn)
                assert(not ok, label .. " must be rejected")
            end
            expect_error("unknown option", function()
                hooks.pre("trafficEntryLaneChoice", "k", function() end, { priorty = 5 })
            end)
            expect_error("non-numeric priority option", function()
                hooks.pre("trafficEntryLaneChoice", "k", function() end, { priority = "5" })
            end)
            expect_error("non-string key option", function()
                hooks.pre("trafficEntryLaneChoice", function() end, { key = 123 })
            end)
            expect_error("fractional positional priority", function()
                hooks.pre("trafficEntryLaneChoice", "k", function() end, 1.5)
            end)
            expect_error("out-of-range positional priority", function()
                hooks.pre("trafficEntryLaneChoice", "k", function() end, 4294967296)
            end)
            expect_error("duplicate priority", function()
                hooks.pre("trafficEntryLaneChoice", "k", function() end, 2, { priority = 3 })
            end)
            expect_error("duplicate key", function()
                hooks.pre("trafficEntryLaneChoice", "k", function() end, { key = "other" })
            end)
            local positional = hooks.pre("trafficEntryLaneChoice", "positional", function() end, 17)
            assert(positional.priority == 17, "positional priority recorded: " .. tostring(positional.priority))
            local optioned = hooks.post("trafficEntryLaneChoice", function() end, { key = "from-options", priority = -3 })
            assert(optioned.key == "from-options", "option key recorded")
            assert(optioned.priority == -3, "option priority recorded")
        "#,
    )
    .exec()
    .expect("strict option parsing");
    reset_global();
}
#[test]
fn base_capability_is_not_given_hook_registration() {
    let lua = Lua::new();
    let error = build_hooks_api(&lua, EngineOwner::Base, live())
        .expect_err("Base must not receive api.hooks registration");
    assert!(
        error
            .to_string()
            .contains("only exposed to mod capabilities"),
        "{error}"
    );
}
