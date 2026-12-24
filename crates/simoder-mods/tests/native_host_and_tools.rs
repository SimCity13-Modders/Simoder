//! Integration tests for `simoder-mods` Native Module Host Boundary (`ABI v2`),
//! decoupled `HostToolRegistry` (zero hard dependency on MCP), and `Simoder-OpenSCP`
//! `build_retail_debug_tools_overlay_package`.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;
use simoder_mods::{
    DEBUG_TOOLS, DEFAULT_CATEGORY, DEFAULT_UI_CATEGORY, HostToolRegistry, ModToolAnnotations,
    ModToolDescriptor, NativeModuleCallbacks, NativeModuleHost, NativeModuleRegistration,
    NativeModuleScopeState, SD_CONTRACT_SHA256_HEX, SD_READY_MENU, SD_READY_RUNTIME, SdHandle,
    SdLifecycleState, SdModuleDescriptorV2, SdModuleDescriptorV2Ex, SdResult,
    build_retail_debug_tool_resources, build_retail_debug_tools_overlay_package,
};

struct MockNativeMcpModule {
    busy_on_drain: AtomicBool,
}

impl MockNativeMcpModule {
    fn new(busy_on_drain: bool) -> Self {
        Self {
            busy_on_drain: AtomicBool::new(busy_on_drain),
        }
    }
}

impl NativeModuleCallbacks for MockNativeMcpModule {
    fn query_v2(&self, host_version: u32, descriptor: &mut SdModuleDescriptorV2) -> SdResult {
        if host_version != 2 {
            return SdResult::Version;
        }
        descriptor.fill_canonical()
    }

    fn prepare_v2(&self, _owner: SdHandle) -> SdResult {
        SdResult::Ok
    }

    fn admit_v2(&self, _owner: SdHandle) -> SdResult {
        SdResult::Ok
    }

    fn quiesce_v2(&self, _owner: SdHandle) -> SdResult {
        SdResult::Ok
    }

    fn drain_v2(&self, _owner: SdHandle) -> SdResult {
        if self.busy_on_drain.load(Ordering::SeqCst) {
            SdResult::Busy
        } else {
            SdResult::Ok
        }
    }
}

/// Module whose `AdmitV2` fails while its drain is still busy (in-flight callback stand-in).
struct FailedAdmissionModule {
    busy_on_drain: AtomicBool,
}

impl NativeModuleCallbacks for FailedAdmissionModule {
    fn query_v2(&self, host_version: u32, descriptor: &mut SdModuleDescriptorV2) -> SdResult {
        if host_version != 2 {
            return SdResult::Version;
        }
        descriptor.fill_canonical()
    }

    fn prepare_v2(&self, _owner: SdHandle) -> SdResult {
        SdResult::Ok
    }

    fn admit_v2(&self, _owner: SdHandle) -> SdResult {
        SdResult::OperationFailed
    }

    fn quiesce_v2(&self, _owner: SdHandle) -> SdResult {
        SdResult::Ok
    }

    fn drain_v2(&self, _owner: SdHandle) -> SdResult {
        if self.busy_on_drain.load(Ordering::SeqCst) {
            SdResult::Busy
        } else {
            SdResult::Ok
        }
    }
}

#[test]
fn failed_admission_with_busy_drain_stays_stopping_until_retry_then_repares_cleanly() {
    let mut host = NativeModuleHost::with_limits(2, 4);
    host.set_runtime_readiness(
        true,
        SdLifecycleState::Ready,
        SD_READY_RUNTIME | SD_READY_MENU,
    );
    let sha = "b".repeat(64);
    let reg = NativeModuleRegistration {
        module_id: "simoder.failed-admission".into(),
        expected_sha256: sha.clone(),
        observed_sha256: sha,
        source_size_bytes: 64 * 1024,
        mapped_image_bytes: 128 * 1024,
        native_trust_approved: true,
    };
    let module = Arc::new(FailedAdmissionModule {
        busy_on_drain: AtomicBool::new(true),
    });
    let owner = host
        .prepare_module(&reg, Arc::clone(&module) as Arc<dyn NativeModuleCallbacks>)
        .expect("trusted module prepares");
    assert_eq!(host.admit_module(owner), SdResult::OperationFailed);
    assert_eq!(
        host.generation_state(owner),
        Some(NativeModuleScopeState::Stopping),
        "failed admission with in-flight work must stay Stopping, not Drained"
    );
    // The failed-admission cleanup drain is busy while the callback is in flight.
    assert_eq!(host.drain_module(owner), SdResult::Busy);
    assert_eq!(
        host.generation_state(owner),
        Some(NativeModuleScopeState::Stopping)
    );
    // `NativeModuleHost` itself does not schedule retries; without an external retry (the host
    // runtime queues failed admissions and retries before the next admission/shutdown), re-preparing
    // the same mod_id is rejected as Conflict until Drain succeeds.
    assert_eq!(
        host.prepare_module(&reg, Arc::clone(&module) as Arc<dyn NativeModuleCallbacks>),
        Err(SdResult::Conflict)
    );
    module.busy_on_drain.store(false, Ordering::SeqCst);
    assert_eq!(host.drain_module(owner), SdResult::Ok);
    assert_eq!(
        host.generation_state(owner),
        Some(NativeModuleScopeState::Drained)
    );
    // After a successful retry the same module_id can be re-prepared/admitted again.
    let retried = host
        .prepare_module(&reg, Arc::clone(&module) as Arc<dyn NativeModuleCallbacks>)
        .expect("re-prepare after drain");
    assert_ne!(retried, owner);
    assert_eq!(host.admit_module(retried), SdResult::OperationFailed);
    module.busy_on_drain.store(false, Ordering::SeqCst);
    assert_eq!(host.drain_module(retried), SdResult::Ok);
}

#[test]
fn native_module_host_enforces_abi_v2_trust_base_readiness_single_owner_and_image_retention() {
    let mut host = NativeModuleHost::with_limits(2, 4);
    let sha_a = "a".repeat(64);
    let reg = NativeModuleRegistration {
        module_id: "simoder.devtools.mcp".into(),
        expected_sha256: sha_a.clone(),
        observed_sha256: sha_a.clone(),
        source_size_bytes: 256 * 1024,
        mapped_image_bytes: 512 * 1024,
        native_trust_approved: false,
    };

    // Unapproved native trust is rejected before Query/Prepare.
    let module = Arc::new(MockNativeMcpModule::new(true));
    assert_eq!(
        host.prepare_module(&reg, Arc::clone(&module) as Arc<dyn NativeModuleCallbacks>),
        Err(SdResult::Denied)
    );

    let mut trusted_reg = reg;
    trusted_reg.native_trust_approved = true;
    let owner1 = host
        .prepare_module(
            &trusted_reg,
            Arc::clone(&module) as Arc<dyn NativeModuleCallbacks>,
        )
        .expect("Trusted ABI v2 module should stage into Prepared");
    assert_eq!(
        host.generation_state(owner1),
        Some(NativeModuleScopeState::Prepared)
    );

    // Admit before base is ready must return NotReady.
    assert_eq!(host.admit_module(owner1), SdResult::NotReady);

    // Enable base readiness and admit.
    host.set_runtime_readiness(
        true,
        SdLifecycleState::Ready,
        SD_READY_RUNTIME | SD_READY_MENU,
    );
    assert_eq!(host.admit_module(owner1), SdResult::Ok);
    assert_eq!(
        host.generation_state(owner1),
        Some(NativeModuleScopeState::Active)
    );

    // Duplicate active owner for the same module_id is rejected with Conflict.
    assert_eq!(
        host.prepare_module(
            &trusted_reg,
            Arc::clone(&module) as Arc<dyn NativeModuleCallbacks>
        ),
        Err(SdResult::Conflict)
    );

    // Quiesce transitions to Stopping; Drain while BUSY retains Stopping state and never unloads.
    assert_eq!(host.quiesce_module(owner1), SdResult::Ok);
    assert_eq!(
        host.generation_state(owner1),
        Some(NativeModuleScopeState::Stopping)
    );
    assert_eq!(host.drain_module(owner1), SdResult::Busy);
    assert_eq!(
        host.generation_state(owner1),
        Some(NativeModuleScopeState::Stopping)
    );

    // Once in-flight work finishes, Drain transitions to Drained while retaining the image slot.
    module.busy_on_drain.store(false, Ordering::SeqCst);
    assert_eq!(host.drain_module(owner1), SdResult::Ok);
    assert_eq!(
        host.generation_state(owner1),
        Some(NativeModuleScopeState::Drained)
    );
    assert_eq!(host.retained_image_count(), 1);
    assert_eq!(SD_CONTRACT_SHA256_HEX.len(), 64);
}

#[test]
fn decoupled_host_tool_registry_allows_mods_to_register_tools_without_mcp_installed_and_revokes_on_unload()
 {
    let mut registry = HostToolRegistry::new();

    // Mod registers a custom MCP tool while no MCP DevTool mod is installed -> succeeds cleanly!
    registry
        .register_tool(
            ModToolDescriptor {
                owner_mod_id: "example.traffic-analytics".into(),
                owner_generation: 3,
                name: "inspect_congestion".into(),
                description: "Inspect road congestion metrics.".into(),
                input_schema: json!({"type": "object", "properties": {"avenueOnly": {"type": "boolean"}}}),
                output_schema: None,
                required_grants: vec!["mod.traffic.read".into()],
                annotations: ModToolAnnotations::read_only(true),
            },
            Arc::new(|args| {
                let avenue_only = args
                    .get("avenueOnly")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                Ok(json!({"congestionIndex": 0.42, "avenueOnly": avenue_only}))
            }),
        )
        .expect("Mod tool registration must work without MCP installed");

    let listed = registry.list_tools();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        listed[0].name,
        "example.traffic-analytics.inspect_congestion"
    );

    // Invocation without required grant is denied.
    let empty_grants = BTreeSet::new();
    assert_eq!(
        registry.invoke_tool(
            "example.traffic-analytics.inspect_congestion",
            &json!({"avenueOnly": true}),
            &empty_grants
        ),
        Err(SdResult::Denied)
    );

    // Invocation with grant succeeds.
    let mut grants = BTreeSet::new();
    grants.insert("mod.traffic.read".into());
    let res = registry
        .invoke_tool(
            "example.traffic-analytics.inspect_congestion",
            &json!({"avenueOnly": true}),
            &grants,
        )
        .unwrap();
    assert_eq!(res["congestionIndex"], json!(0.42));
    assert_eq!(res["avenueOnly"], json!(true));

    // When the mod is disabled or reloaded, its generation is revoked and tools become unreachable.
    assert_eq!(
        registry.revoke_mod_generation("example.traffic-analytics", 3),
        1
    );
    assert!(registry.list_tools().is_empty());
    assert_eq!(
        registry.invoke_tool(
            "example.traffic-analytics.inspect_congestion",
            &json!({}),
            &grants
        ),
        Err(SdResult::Invalid)
    );
}

#[test]
fn openscp_debug_tools_overlay_builder_rejects_empty_packages_deterministically() {
    let dir = tempfile::tempdir().unwrap();
    let empty_pkg_path = dir.path().join("empty.package");
    let empty_bytes = simoder_formats::write_uncompressed_overlay(&[]).unwrap();
    std::fs::write(&empty_pkg_path, empty_bytes).unwrap();

    let err = build_retail_debug_tools_overlay_package(
        &empty_pkg_path,
        Some(DEFAULT_CATEGORY),
        Some(DEFAULT_UI_CATEGORY),
    )
    .expect_err("Missing debug tool definitions must fail deterministically");
    assert!(
        err.to_string()
            .contains(&format!("0x{:08X}", DEBUG_TOOLS[0]))
    );
}

/// @summary Prepare all three debug-tool replacements without publishing partial resources.
#[test]
fn debug_tool_resources_are_owner_scoped_validated_and_hashed() {
    use simoder_core::{Digest, Sha256, Tgi, hex};
    use simoder_formats::sc_properties::PropertyEncoding;
    use simoder_formats::{
        Key, Kind, PropType, Property, PropertyFile, Value, build_resource_overlay,
    };
    use simoder_mods::{
        HASH_PARENT, HASH_TOOL_CATEGORY, HASH_UI_TOOL_CATEGORY, LIVE_TOOL_PARENT, PROP_TYPE_ID,
        RawResourceOperation, TOOL_GROUP,
    };

    let make_key = |hash, instance| Property {
        hash,
        prop_type: PropType::Key,
        kind: Kind::Scalar(Value::Key(Key {
            type_id: PROP_TYPE_ID,
            group: TOOL_GROUP,
            instance,
        })),
        encoding: PropertyEncoding::default(),
    };
    let payload = PropertyFile {
        values: vec![
            make_key(HASH_TOOL_CATEGORY, 0x11111111),
            make_key(HASH_UI_TOOL_CATEGORY, 0x22222222),
            make_key(HASH_PARENT, 0x33333333),
        ],
        claimed_count: 3,
    }
    .encode_canonical()
    .unwrap();
    let entries: Vec<_> = DEBUG_TOOLS
        .iter()
        .map(|instance| {
            (
                Tgi {
                    type_id: PROP_TYPE_ID,
                    group: TOOL_GROUP,
                    instance: *instance,
                },
                payload.clone(),
            )
        })
        .collect();
    let temp = tempfile::tempdir().unwrap();
    let package = temp.path().join("game.package");
    std::fs::write(&package, build_resource_overlay(&entries).unwrap()).unwrap();
    let (resources, patches) =
        build_retail_debug_tool_resources(&package, "simoder.devtools", None, None).unwrap();
    assert_eq!(resources.len(), 3);
    assert_eq!(patches.len(), 3);
    for (resource, expected_instance) in resources.iter().zip(DEBUG_TOOLS) {
        assert_eq!(resource.owner, "simoder.devtools");
        assert_eq!(resource.operation, RawResourceOperation::Replace);
        assert_eq!(
            resource.id,
            format!("{PROP_TYPE_ID:08X}:{TOOL_GROUP:08X}:{expected_instance:016X}")
        );
        assert_eq!(
            resource.sha256,
            hex::encode(Sha256::digest(&resource.bytes))
        );
        let decoded = PropertyFile::parse(&resource.bytes).unwrap();
        for (hash, expected) in [
            (HASH_TOOL_CATEGORY, DEFAULT_CATEGORY),
            (HASH_UI_TOOL_CATEGORY, DEFAULT_UI_CATEGORY),
            (HASH_PARENT, LIVE_TOOL_PARENT),
        ] {
            assert!(
                matches!(decoded.get(hash).map(|p| &p.kind), Some(Kind::Scalar(Value::Key(key))) if key.instance == expected)
            );
        }
    }
    assert!(build_retail_debug_tool_resources(&package, "../bad", None, None).is_err());
    std::fs::write(&package, build_resource_overlay(&entries[..2]).unwrap()).unwrap();
    assert!(build_retail_debug_tool_resources(&package, "simoder.devtools", None, None).is_err());
}

/// @summary Qualify debug-tool preparation against an explicitly supplied local retail package.
#[test]
#[ignore = "requires SIMODER_RETAIL_PACKAGE pointing to an installed retail package"]
fn debug_tool_resources_prepare_from_local_retail_package() {
    let path =
        std::env::var_os("SIMODER_RETAIL_PACKAGE").expect("SIMODER_RETAIL_PACKAGE must be set");
    let (resources, patches) = build_retail_debug_tool_resources(
        std::path::Path::new(&path),
        "simoder.devtools",
        None,
        None,
    )
    .expect("retail package must contain valid debug-tool definitions");
    assert_eq!(resources.len(), 3);
    assert_eq!(patches.len(), 3);
}

struct CompatCallbacks {
    contract_sha256: [u8; 32],
    ex: Option<SdModuleDescriptorV2Ex>,
    ex_result: SdResult,
}

impl CompatCallbacks {
    fn new(contract_sha256: [u8; 32]) -> Self {
        Self {
            contract_sha256,
            ex: None,
            ex_result: SdResult::Ok,
        }
    }

    fn with_ex(mut self, ex: SdModuleDescriptorV2Ex) -> Self {
        self.ex = Some(ex);
        self
    }

    fn with_ex_result(mut self, result: SdResult) -> Self {
        self.ex_result = result;
        self
    }
}

impl NativeModuleCallbacks for CompatCallbacks {
    fn query_v2(&self, host_version: u32, descriptor: &mut SdModuleDescriptorV2) -> SdResult {
        if host_version != 2 {
            return SdResult::Version;
        }
        let result = descriptor.fill_canonical();
        descriptor.contract_sha256 = self.contract_sha256;
        result
    }

    fn query_v2_ex(
        &self,
        host_version: u32,
        descriptor: &mut SdModuleDescriptorV2Ex,
    ) -> Option<SdResult> {
        if host_version != 2 {
            return Some(SdResult::Version);
        }
        let ex = self.ex?;
        *descriptor = ex;
        descriptor.contract_sha256 = self.contract_sha256;
        Some(self.ex_result)
    }

    fn prepare_v2(&self, _owner: SdHandle) -> SdResult {
        SdResult::Ok
    }

    fn admit_v2(&self, _owner: SdHandle) -> SdResult {
        SdResult::Ok
    }

    fn quiesce_v2(&self, _owner: SdHandle) -> SdResult {
        SdResult::Ok
    }

    fn drain_v2(&self, _owner: SdHandle) -> SdResult {
        SdResult::Ok
    }
}

fn compat_registration(module_id: &str) -> NativeModuleRegistration {
    let sha = "b".repeat(64);
    NativeModuleRegistration {
        module_id: module_id.into(),
        expected_sha256: sha.clone(),
        observed_sha256: sha,
        source_size_bytes: 4096,
        mapped_image_bytes: 8192,
        native_trust_approved: true,
    }
}

fn ex_descriptor() -> SdModuleDescriptorV2Ex {
    let mut descriptor = SdModuleDescriptorV2Ex::new_for_query();
    descriptor.header.size = 56;
    descriptor.header.version = 1;
    descriptor.abi_major = 2;
    descriptor.abi_minor = 1;
    descriptor.min_host_minor = 0;
    descriptor.feature_bits = 0;
    descriptor
}

#[test]
fn native_host_accepts_old_v2_contract_digest_for_compatible_layout() {
    let mut host = NativeModuleHost::with_limits(2, 4);
    let callbacks = Arc::new(CompatCallbacks::new([0xAA; 32]));
    let owner = host
        .prepare_module(
            &compat_registration("author.old-v2"),
            callbacks as Arc<dyn NativeModuleCallbacks>,
        )
        .expect("compatible v2 layout must be accepted even with an older digest");
    assert_eq!(
        host.generation_state(owner),
        Some(NativeModuleScopeState::Prepared)
    );
}

#[test]
fn native_host_accepts_abi_2_1_query_ex() {
    let mut host = NativeModuleHost::with_limits(2, 4);
    let callbacks = Arc::new(
        CompatCallbacks::new(simoder_mods::SD_CONTRACT_SHA256_BYTES).with_ex(ex_descriptor()),
    );
    let owner = host
        .prepare_module(
            &compat_registration("author.v21"),
            callbacks as Arc<dyn NativeModuleCallbacks>,
        )
        .expect("ABI 2.1 QueryV2Ex must be accepted");
    assert_eq!(
        host.generation_state(owner),
        Some(NativeModuleScopeState::Prepared)
    );
}

#[test]
fn native_host_rejects_incompatible_abi_2_1_descriptors() {
    let mut host = NativeModuleHost::with_limits(8, 16);

    let mut future_minor = ex_descriptor();
    future_minor.abi_minor = 2;
    let callbacks = Arc::new(
        CompatCallbacks::new(simoder_mods::SD_CONTRACT_SHA256_BYTES).with_ex(future_minor),
    );
    assert_eq!(
        host.prepare_module(
            &compat_registration("author.future-minor"),
            callbacks as Arc<dyn NativeModuleCallbacks>,
        ),
        Err(SdResult::Version)
    );

    let mut feature = ex_descriptor();
    feature.feature_bits = 1;
    let callbacks =
        Arc::new(CompatCallbacks::new(simoder_mods::SD_CONTRACT_SHA256_BYTES).with_ex(feature));
    assert_eq!(
        host.prepare_module(
            &compat_registration("author.unknown-feature"),
            callbacks as Arc<dyn NativeModuleCallbacks>,
        ),
        Err(SdResult::Version)
    );

    let callbacks = Arc::new(
        CompatCallbacks::new(simoder_mods::SD_CONTRACT_SHA256_BYTES)
            .with_ex(ex_descriptor())
            .with_ex_result(SdResult::Version),
    );
    assert_eq!(
        host.prepare_module(
            &compat_registration("author.ex-version"),
            callbacks as Arc<dyn NativeModuleCallbacks>,
        ),
        Err(SdResult::Version)
    );
}
