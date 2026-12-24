//! Load real SDK compatibility fixture DLLs through the host lifecycle.
#![cfg(all(target_arch = "x86", target_os = "windows"))]
#![allow(unsafe_code)]

use std::ffi::{CString, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use simoder_core::{Digest, Sha256, hex};
use simoder_mods::{
    NativeModuleCallbacks, NativeModuleHost, NativeModuleRegistration, NativeModuleScopeState,
    SD_CONTRACT_SHA256_BYTES, SD_READY_MENU, SD_READY_RUNTIME, SdHandle, SdLifecycleState,
    SdModuleDescriptorV2, SdModuleDescriptorV2Ex, SdResult,
};
use windows_sys::Win32::Foundation::FreeLibrary;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

type Module = *mut c_void;
type FarProc = unsafe extern "system" fn() -> isize;
type QueryV2 = unsafe extern "C" fn(u32, *mut SdModuleDescriptorV2) -> u32;
type QueryV2Ex = unsafe extern "C" fn(u32, *mut SdModuleDescriptorV2Ex) -> u32;
type Lifecycle = unsafe extern "C" fn(*const RawHostApi) -> u32;
type OwnerLifecycle = unsafe extern "C" fn(SdHandle) -> u32;

#[repr(C)]
struct RawHostApi {
    header: simoder_mods::SdHeader,
    owner: SdHandle,
    lifecycle: *const c_void,
    dispatch: *const c_void,
    credentials: *const c_void,
    semantic: *const c_void,
}

struct RawCallbacks {
    query: QueryV2,
    query_ex: Option<QueryV2Ex>,
    prepare: Lifecycle,
    admit: OwnerLifecycle,
    quiesce: OwnerLifecycle,
    drain: OwnerLifecycle,
}

impl NativeModuleCallbacks for RawCallbacks {
    fn query_v2(&self, host_version: u32, descriptor: &mut SdModuleDescriptorV2) -> SdResult {
        // SAFETY: The fixture export has the SDK-declared ABI v2 signature.
        let code = unsafe { (self.query)(host_version, descriptor) };
        SdResult::from_repr(code).unwrap_or(SdResult::Invalid)
    }

    fn query_v2_ex(
        &self,
        host_version: u32,
        descriptor: &mut SdModuleDescriptorV2Ex,
    ) -> Option<SdResult> {
        // SAFETY: The fixture export has the SDK-declared ABI 2.1 signature.
        let query = self.query_ex?;
        let code = unsafe { query(host_version, descriptor) };
        Some(SdResult::from_repr(code).unwrap_or(SdResult::Invalid))
    }

    fn prepare_v2(&self, owner: SdHandle) -> SdResult {
        let host = RawHostApi {
            header: simoder_mods::SdHeader {
                size: std::mem::size_of::<RawHostApi>() as u32,
                version: 2,
            },
            owner,
            lifecycle: std::ptr::null(),
            dispatch: std::ptr::null(),
            credentials: std::ptr::null(),
            semantic: std::ptr::null(),
        };
        // SAFETY: `host` is a valid stack value for the duration of the call.
        let code = unsafe { (self.prepare)(&host) };
        SdResult::from_repr(code).unwrap_or(SdResult::Invalid)
    }

    fn admit_v2(&self, owner: SdHandle) -> SdResult {
        // SAFETY: Owner is the host-issued handle for this generation.
        let code = unsafe { (self.admit)(owner) };
        SdResult::from_repr(code).unwrap_or(SdResult::Invalid)
    }

    fn quiesce_v2(&self, owner: SdHandle) -> SdResult {
        // SAFETY: Owner is the host-issued handle for this generation.
        let code = unsafe { (self.quiesce)(owner) };
        SdResult::from_repr(code).unwrap_or(SdResult::Invalid)
    }

    fn drain_v2(&self, owner: SdHandle) -> SdResult {
        // SAFETY: Owner is the host-issued handle for this generation.
        let code = unsafe { (self.drain)(owner) };
        SdResult::from_repr(code).unwrap_or(SdResult::Invalid)
    }
}

struct Fixture {
    module: Module,
    bytes: Vec<u8>,
    sha256: String,
    callbacks: Arc<RawCallbacks>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // SAFETY: The module was loaded by this fixture and is no longer used.
        unsafe {
            FreeLibrary(self.module);
        }
    }
}

fn compat_root() -> PathBuf {
    let path = std::env::var_os("SIMODER_SDK_COMPAT").map_or_else(
        || {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../Simoder-SDK/tests/native-compat")
                .to_path_buf()
        },
        PathBuf::from,
    );
    path.canonicalize()
        .expect("Simoder-SDK tests/native-compat")
}

fn load_symbol(module: Module, name: &str) -> FarProc {
    let name = CString::new(name).expect("symbol name");
    // SAFETY: `module` is a loaded PE image and `name` is NUL-terminated ASCII.
    let proc = unsafe { GetProcAddress(module, name.as_ptr() as *const u8) };
    proc.expect("fixture export must exist")
}

fn load_fixture(id: &str) -> Fixture {
    let root = compat_root();
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(root.join("fixtures.json")).expect("fixtures.json"),
    )
    .expect("valid fixtures.json");
    let entry = manifest["fixtures"]
        .as_array()
        .expect("fixtures array")
        .iter()
        .find(|entry| entry["id"] == id)
        .expect("fixture id");
    let relative = entry["dll"].as_str().expect("fixture dll");
    let path = root.join(relative);
    let bytes = std::fs::read(&path).expect("fixture DLL");
    let expected = entry["dllSha256"].as_str().expect("fixture sha256");
    let sha256 = hex::encode(Sha256::digest(&bytes));
    assert_eq!(sha256, expected, "fixture {id} hash mismatch");

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: Absolute fixture path is NUL-terminated and the DLL was hash-pinned above.
    let module = unsafe { LoadLibraryW(wide.as_ptr()) };
    assert!(
        !module.is_null(),
        "LoadLibraryW failed for {}",
        path.display()
    );

    let callbacks = Arc::new(RawCallbacks {
        // SAFETY: Export names and signatures are pinned by fixtures.json/SDK.
        query: unsafe {
            std::mem::transmute::<FarProc, QueryV2>(load_symbol(module, "SimoderModule_QueryV2"))
        },
        query_ex: entry["hasQueryV2Ex"].as_bool().unwrap_or(false).then(|| {
            // SAFETY: Export name and signature are pinned by fixtures.json/SDK.
            unsafe {
                std::mem::transmute::<FarProc, QueryV2Ex>(load_symbol(
                    module,
                    "SimoderModule_QueryV2Ex",
                ))
            }
        }),
        // SAFETY: Export signatures are the SDK-declared ABI v2 lifecycle.
        prepare: unsafe {
            std::mem::transmute::<FarProc, Lifecycle>(load_symbol(
                module,
                "SimoderModule_PrepareV2",
            ))
        },
        // SAFETY: Export signatures are the SDK-declared ABI v2 lifecycle.
        admit: unsafe {
            std::mem::transmute::<FarProc, OwnerLifecycle>(load_symbol(
                module,
                "SimoderModule_AdmitV2",
            ))
        },
        // SAFETY: Export signatures are the SDK-declared ABI v2 lifecycle.
        quiesce: unsafe {
            std::mem::transmute::<FarProc, OwnerLifecycle>(load_symbol(
                module,
                "SimoderModule_QuiesceV2",
            ))
        },
        // SAFETY: Export signatures are the SDK-declared ABI v2 lifecycle.
        drain: unsafe {
            std::mem::transmute::<FarProc, OwnerLifecycle>(load_symbol(
                module,
                "SimoderModule_DrainV2",
            ))
        },
    });

    Fixture {
        module,
        bytes,
        sha256,
        callbacks,
    }
}

fn registration(fixture: &Fixture, module_id: &str) -> NativeModuleRegistration {
    NativeModuleRegistration {
        module_id: module_id.into(),
        expected_sha256: fixture.sha256.clone(),
        observed_sha256: fixture.sha256.clone(),
        source_size_bytes: fixture.bytes.len(),
        mapped_image_bytes: fixture.bytes.len(),
        native_trust_approved: true,
    }
}

fn run_lifecycle(id: &str) {
    let fixture = load_fixture(id);
    let mut descriptor = SdModuleDescriptorV2::new_for_query();
    // Old-host simulation: baseline QueryV2 alone must succeed for both fixtures.
    // SAFETY: The fixture export has the SDK-declared ABI v2 signature.
    let code = unsafe { (fixture.callbacks.query)(2, &mut descriptor) };
    assert_eq!(code, SdResult::Ok as u32, "{id} QueryV2");
    assert_eq!(
        descriptor.validate_compatible(),
        SdResult::Ok,
        "{id} baseline"
    );
    assert_eq!(descriptor.contract_sha256, SD_CONTRACT_SHA256_BYTES);

    let mut host = NativeModuleHost::with_limits(8, 16);
    let owner = host
        .prepare_module(
            &registration(&fixture, &format!("fixture.{id}")),
            Arc::clone(&fixture.callbacks) as Arc<dyn NativeModuleCallbacks>,
        )
        .unwrap_or_else(|error| panic!("{id} prepare failed: {error:?}"));
    assert_eq!(
        host.generation_state(owner),
        Some(NativeModuleScopeState::Prepared)
    );
    assert_eq!(host.admit_module(owner), SdResult::NotReady, "{id} no Base");
    host.set_runtime_readiness(
        true,
        SdLifecycleState::Ready,
        SD_READY_RUNTIME | SD_READY_MENU,
    );
    assert_eq!(host.admit_module(owner), SdResult::Ok, "{id} admit");
    assert_eq!(
        host.generation_state(owner),
        Some(NativeModuleScopeState::Active)
    );
    assert_eq!(host.quiesce_module(owner), SdResult::Ok, "{id} quiesce");
    assert_eq!(
        host.generation_state(owner),
        Some(NativeModuleScopeState::Stopping)
    );
    assert_eq!(host.drain_module(owner), SdResult::Ok, "{id} drain");
    assert_eq!(
        host.generation_state(owner),
        Some(NativeModuleScopeState::Drained)
    );
}

#[test]
fn native_compat_fixtures_complete_lifecycle() {
    run_lifecycle("v2.0");
    run_lifecycle("v2.1");
}

#[test]
fn native_compat_rejects_a_bad_pin_without_preparing() {
    let fixture = load_fixture("v2.0");
    let mut bad = registration(&fixture, "fixture.bad-pin");
    bad.expected_sha256 = "0".repeat(64);
    let mut host = NativeModuleHost::with_limits(8, 16);
    assert_eq!(
        host.prepare_module(
            &bad,
            Arc::clone(&fixture.callbacks) as Arc<dyn NativeModuleCallbacks>
        ),
        Err(SdResult::Denied)
    );
}

struct BadMajorCallbacks;

impl NativeModuleCallbacks for BadMajorCallbacks {
    fn query_v2(&self, _host_version: u32, descriptor: &mut SdModuleDescriptorV2) -> SdResult {
        let _ = descriptor.fill_canonical();
        descriptor.host_version = 3;
        SdResult::Ok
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

#[test]
fn native_compat_rejects_an_unknown_major() {
    let mut host = NativeModuleHost::with_limits(8, 16);
    let sha = "a".repeat(64);
    let reg = NativeModuleRegistration {
        module_id: "fixture.future".into(),
        expected_sha256: sha.clone(),
        observed_sha256: sha,
        source_size_bytes: 4096,
        mapped_image_bytes: 4096,
        native_trust_approved: true,
    };
    assert_eq!(
        host.prepare_module(&reg, Arc::new(BadMajorCallbacks)),
        Err(SdResult::Version)
    );
}
