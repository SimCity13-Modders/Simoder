//! Integration tests for `simoder-d3d9` host validation, D3D9 exports, PE32 parsing, COM vftable/shader checks, and bootstrap coordination.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use simoder_d3d9::{
    BootstrapCoordinator, BootstrapOutcome, COFF_MACHINE_X86, D3D9_EXPORT_COUNT, D3d9Error,
    D3d9Export, D3d9ForwardingTable, IMAGE_SCN_MEM_EXECUTE, IntegratedSimoderRuntime, ModuleRange,
    PROXY_DISABLED_MARKER_FILE, Pe32Image, SIMODER_RUST_ABI_VERSION,
    SUPPORTED_GAME_DISK_TEXT_SHA256, SUPPORTED_GAME_FILE_SHA256, SUPPORTED_GAME_TEXT_SHA256,
    ShaderKind, all_d3d9_exports, assess_game_executable, assess_pe32_bytes, inspect_shader_blob,
    is_simcity_executable, lookup_export_by_name, lookup_export_by_ordinal, render_module_def,
    runtime_abi_version, validate_com_vftable, verify_retail_build_digests,
};
use simoder_formats::DeveloperConsoleConfig;
use simoder_mods::{
    ModToolAnnotations, ModToolDescriptor, NativeModuleCallbacks, NativeModuleRegistration,
    NativeModuleScopeState, SdHandle, SdLifecycleState, SdModuleDescriptorV2, SdResult,
};

fn build_synthetic_pe32() -> Vec<u8> {
    let mut img = vec![0_u8; 0x220];
    img[0] = b'M';
    img[1] = b'Z';
    let nt: usize = 0x80;
    img[0x3C..0x40].copy_from_slice(&(nt as u32).to_le_bytes());
    img[nt..nt + 4].copy_from_slice(b"PE\0\0");
    // COFF FileHeader
    img[nt + 4..nt + 6].copy_from_slice(&COFF_MACHINE_X86.to_le_bytes());
    img[nt + 6..nt + 8].copy_from_slice(&1_u16.to_le_bytes());
    img[nt + 20..nt + 22].copy_from_slice(&96_u16.to_le_bytes());
    // PE32 OptionalHeader (StandardFields32 + WindowsFields32 = 96 bytes)
    img[nt + 24..nt + 26].copy_from_slice(&0x010B_u16.to_le_bytes());
    img[nt + 24 + 16..nt + 24 + 20].copy_from_slice(&0x1000_u32.to_le_bytes());
    img[nt + 24 + 28..nt + 24 + 32].copy_from_slice(&0x0040_0000_u32.to_le_bytes());
    img[nt + 24 + 56..nt + 24 + 60].copy_from_slice(&0x2000_u32.to_le_bytes());
    // Section header .text at nt + 24 + 96 = 0xF8
    let sec = nt + 24 + 96;
    img[sec..sec + 8].copy_from_slice(b".text\0\0\0");
    img[sec + 8..sec + 12].copy_from_slice(&32_u32.to_le_bytes());
    img[sec + 12..sec + 16].copy_from_slice(&0x1000_u32.to_le_bytes());
    img[sec + 16..sec + 20].copy_from_slice(&32_u32.to_le_bytes());
    img[sec + 20..sec + 24].copy_from_slice(&0x200_u32.to_le_bytes());
    img[sec + 36..sec + 40].copy_from_slice(&(IMAGE_SCN_MEM_EXECUTE | 0x20).to_le_bytes());
    // Code at 0x200 (RVA 0x1000, VA 0x0040_1000): E8 rel32 -> 0x0040_2000 (disp = 0x0FFB)
    img[0x200] = 0xE8;
    img[0x201..0x205].copy_from_slice(&0x0FFB_i32.to_le_bytes());
    img[0x205] = 0xC3;
    // Constant 0x1234_5678 at file offset 0x208 (RVA 0x1008)
    img[0x208..0x20C].copy_from_slice(&0x1234_5678_u32.to_le_bytes());
    img
}

#[test]
fn matches_simcity_executable_case_insensitively() {
    assert!(is_simcity_executable(Path::new(
        r"C:\Games\SimCity\SimCity\SimCity.exe"
    )));
    assert!(is_simcity_executable(Path::new("simcity.EXE")));
    assert!(!is_simcity_executable(Path::new(
        r"C:\Games\SimCity\EADesktop.exe"
    )));
    assert!(!is_simcity_executable(Path::new("")));
}

#[test]
fn returns_configured_abi_version() {
    assert_eq!(runtime_abi_version(), SIMODER_RUST_ABI_VERSION);
}

#[test]
fn d3d9_export_table_covers_all_23_ordinals_and_renders_def() {
    let table = all_d3d9_exports();
    assert_eq!(table.len(), D3D9_EXPORT_COUNT);
    assert_eq!(table.first(), Some(&D3d9Export::Ordinal16));
    assert_eq!(table.last(), Some(&D3d9Export::Direct3DCreate9Ex));

    let create = lookup_export_by_name("Direct3DCreate9").unwrap();
    assert_eq!(create, D3d9Export::Direct3DCreate9);
    assert_eq!(create.ordinal(), 37);
    assert_eq!(create.index(), 21);
    assert!(create.triggers_bootstrap());

    let create_ex = lookup_export_by_ordinal(38).unwrap();
    assert_eq!(create_ex, D3d9Export::Direct3DCreate9Ex);
    assert_eq!(create_ex.symbol_name(), Some("Direct3DCreate9Ex"));
    assert!(create_ex.triggers_bootstrap());

    let perf = lookup_export_by_name("D3DPERF_GetStatus").unwrap();
    assert_eq!(perf, D3d9Export::D3DPERF_GetStatus);
    assert_eq!(perf.ordinal(), 29);
    assert!(!perf.triggers_bootstrap());

    let ordinal_only = lookup_export_by_ordinal(16).unwrap();
    assert_eq!(ordinal_only, D3d9Export::Ordinal16);
    assert_eq!(ordinal_only.symbol_name(), None);
    assert_eq!(ordinal_only.index(), 0);

    assert!(lookup_export_by_ordinal(15).is_none());
    assert!(lookup_export_by_ordinal(39).is_none());

    let def = render_module_def();
    assert!(def.contains("Direct3DCreate9=_SimoderDirect3DCreate9@4 @37"));
    assert!(def.contains("Direct3DCreate9Ex=_SimoderDirect3DCreate9Ex@8 @38"));
    assert!(def.contains("SimoderOrdinal16=SimoderProxyOrdinal16 @16 NONAME"));
}

#[test]
fn pe32_parser_validates_sections_rva_mapping_and_e8_relative_calls() {
    let bytes = build_synthetic_pe32();
    let pe = Pe32Image::parse(&bytes).unwrap();
    assert_eq!(pe.machine(), COFF_MACHINE_X86);
    assert_eq!(pe.image_base(), 0x0040_0000);
    assert_eq!(pe.entry_point_rva(), 0x1000);
    assert_eq!(pe.file_offset_to_rva(0x208), Some(0x1008));
    assert_eq!(
        pe.find_section(".text").map(|s| s.is_executable()),
        Some(true)
    );
    assert_eq!(
        pe.find_value_in_executable_sections(0x1234_5678, 8),
        vec![0x1008]
    );
    assert_eq!(
        pe.find_relative_call_references(0x0040_2000, 8),
        vec![0x1000]
    );

    let assessment = assess_pe32_bytes(&bytes).unwrap();
    assert_eq!(assessment.machine, COFF_MACHINE_X86);
    assert!(assessment.text_sha256.is_some());
    assert!(!assessment.verified_retail_file);
    assert!(!assessment.verified_retail_text);

    assert!(matches!(
        Pe32Image::parse(b"NOT_PE"),
        Err(D3d9Error::InvalidPe(_))
    ));

    let mut overflow_pe = build_synthetic_pe32();
    let sec = 0x80 + 24 + 96;
    overflow_pe[sec + 12..sec + 16].copy_from_slice(&0xFFFF_FFF0_u32.to_le_bytes());
    assert!(matches!(
        Pe32Image::parse(&overflow_pe),
        Err(D3d9Error::InvalidPe(_))
    ));
}

#[test]
fn build_assessment_compares_raw_disk_text_against_disk_digest_and_keeps_loaded_digest_distinct() {
    assert_eq!(SUPPORTED_GAME_DISK_TEXT_SHA256.len(), 64);
    assert_eq!(SUPPORTED_GAME_TEXT_SHA256.len(), 64);
    assert_ne!(
        SUPPORTED_GAME_DISK_TEXT_SHA256, SUPPORTED_GAME_TEXT_SHA256,
        "raw on-disk .text and loaded/relocated .text are different identities"
    );
    assert_eq!(
        SUPPORTED_GAME_TEXT_SHA256,
        simoder_scripting::RETAIL_SIMCITY_TEXT_SHA256,
        "loaded digest stays aligned with the engine catalog"
    );
    // Direct regression guard for the pre-fix bug: a raw on-disk .text digest must be accepted
    // only by the disk pin, and the loaded/relocated digest must never satisfy that pin.
    assert_eq!(
        verify_retail_build_digests(
            SUPPORTED_GAME_FILE_SHA256,
            Some(SUPPORTED_GAME_DISK_TEXT_SHA256)
        ),
        (true, true),
        "retail full file + raw disk .text verify"
    );
    assert_eq!(
        verify_retail_build_digests(SUPPORTED_GAME_FILE_SHA256, Some(SUPPORTED_GAME_TEXT_SHA256)),
        (true, false),
        "the loaded/relocated .text digest must not satisfy the raw disk .text pin"
    );
    assert_eq!(
        verify_retail_build_digests(SUPPORTED_GAME_FILE_SHA256, None),
        (true, false),
        "a missing .text section cannot verify the text pin"
    );
    assert_eq!(
        verify_retail_build_digests(
            "0000000000000000000000000000000000000000000000000000000000000000",
            Some(SUPPORTED_GAME_DISK_TEXT_SHA256)
        ),
        (false, true),
        "a wrong full file still fails the file pin even with a matching raw .text"
    );
    // The synthetic PE is not the retail build; neither its raw .text nor its file matches.
    let bytes = build_synthetic_pe32();
    let assessment = assess_pe32_bytes(&bytes).unwrap();
    assert!(!assessment.verified_retail_file);
    assert!(!assessment.verified_retail_text);
    assert_ne!(
        assessment.text_sha256.as_deref(),
        Some(SUPPORTED_GAME_DISK_TEXT_SHA256)
    );
    assert_ne!(
        assessment.text_sha256.as_deref(),
        Some(SUPPORTED_GAME_TEXT_SHA256),
        "assessment must not compare raw bytes to the loaded digest"
    );
    // A tampered .text changes the raw section digest and still fails verification.
    let mut tampered = bytes.clone();
    tampered[0x200] ^= 0xFF;
    let tampered_assessment = assess_pe32_bytes(&tampered).unwrap();
    assert_ne!(tampered_assessment.text_sha256, assessment.text_sha256);
    assert!(!tampered_assessment.verified_retail_text);
}

fn retail_simcity_executable_path() -> PathBuf {
    std::env::var_os("SIMODER_RETAIL_SIMCITY_EXE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Games\SimCity\SimCity\SimCity.exe"))
}

/// Environment-dependent verification of the real retail executable; run explicitly with
/// `--ignored` on a host that has SimCity installed (or set `SIMODER_RETAIL_SIMCITY_EXE`).
#[test]
#[ignore = "requires an installed retail SimCity.exe (SIMODER_RETAIL_SIMCITY_EXE or C:\\Games\\SimCity\\SimCity\\SimCity.exe)"]
fn retail_game_executable_verifies_full_file_and_raw_disk_text_and_rejects_tampered_copies() {
    let path = retail_simcity_executable_path();
    assert!(
        path.is_file(),
        "retail executable not found at {}; set SIMODER_RETAIL_SIMCITY_EXE",
        path.display()
    );
    let assessment = assess_game_executable(&path).expect("parse retail PE32 executable");
    assert_eq!(assessment.file_sha256, SUPPORTED_GAME_FILE_SHA256);
    assert_eq!(
        assessment.text_sha256.as_deref(),
        Some(SUPPORTED_GAME_DISK_TEXT_SHA256),
        "assessment must hash raw on-disk .text bytes"
    );
    assert!(assessment.verified_retail_file);
    assert!(assessment.verified_retail_text);

    let bytes = fs::read(&path).unwrap();
    let pe = Pe32Image::parse(&bytes).unwrap();
    let text = pe.find_section(".text").expect(".text section");
    let rdata = pe.find_section(".rdata").expect(".rdata section");

    // A changed byte inside .text breaks both the full-file and raw .text pins.
    let mut bad_text = bytes.clone();
    let text_off = text.raw_offset as usize;
    bad_text[text_off] ^= 0xFF;
    let bad_text_assessment = assess_pe32_bytes(&bad_text).unwrap();
    assert!(!bad_text_assessment.verified_retail_file);
    assert!(!bad_text_assessment.verified_retail_text);
    assert_ne!(
        bad_text_assessment.text_sha256.as_deref(),
        Some(SUPPORTED_GAME_DISK_TEXT_SHA256)
    );

    // A changed byte outside .text breaks the full-file pin only; raw .text still matches.
    let mut bad_rdata = bytes.clone();
    let rdata_off = rdata.raw_offset as usize;
    bad_rdata[rdata_off] ^= 0xFF;
    let bad_rdata_assessment = assess_pe32_bytes(&bad_rdata).unwrap();
    assert!(!bad_rdata_assessment.verified_retail_file);
    assert!(bad_rdata_assessment.verified_retail_text);
    assert_eq!(
        bad_rdata_assessment.text_sha256.as_deref(),
        Some(SUPPORTED_GAME_DISK_TEXT_SHA256)
    );
}

#[test]
fn com_vftable_validator_accepts_rdata_vftables_and_rejects_non_exec_methods() {
    let d3d9_mod = ModuleRange::new(0x6000_0000, 0x0020_0000);
    let d3d9_exec = ModuleRange::new(0x6001_0000, 0x0010_0000);
    let game_mod = ModuleRange::new(0x0040_0000, 0x0100_0000);

    // Valid COM vftable sitting in d3d9 .rdata (outside d3d9_exec) with 5 executable methods.
    let vtable_rdata = 0x6015_0000;
    let exec_methods = [
        0x6001_1000,
        0x6001_1200,
        0x6001_1400,
        0x6001_1600,
        0x6001_1800,
    ];
    assert!(validate_com_vftable(
        vtable_rdata,
        &exec_methods,
        d3d9_mod,
        d3d9_exec,
        game_mod
    ));

    // Reject small integer pointers and methods outside executable section.
    assert!(!validate_com_vftable(
        0x0000_0400,
        &exec_methods,
        d3d9_mod,
        d3d9_exec,
        game_mod
    ));
    let mut bad_methods = exec_methods;
    bad_methods[3] = 0x6015_2000; // points to .rdata instead of executable code
    assert!(!validate_com_vftable(
        vtable_rdata,
        &bad_methods,
        d3d9_mod,
        d3d9_exec,
        game_mod
    ));
}

#[test]
fn shader_blob_inspector_identifies_ps_and_vs_version_tokens() {
    let mut ps_blob = Vec::new();
    ps_blob.extend_from_slice(&64_u32.to_le_bytes());
    ps_blob.extend_from_slice(&0xFFFF_0300_u32.to_le_bytes()); // ps_3_0
    let ps = inspect_shader_blob(&ps_blob).unwrap();
    assert_eq!(ps.kind, ShaderKind::Pixel);
    assert_eq!(
        (ps.total_byte_len, ps.major_version, ps.minor_version),
        (64, 3, 0)
    );

    let mut vs_blob = Vec::new();
    vs_blob.extend_from_slice(&32_u32.to_le_bytes());
    vs_blob.extend_from_slice(&0xFFFE_0200_u32.to_le_bytes()); // vs_2_0
    let vs = inspect_shader_blob(&vs_blob).unwrap();
    assert_eq!(vs.kind, ShaderKind::Vertex);
    assert_eq!(
        (vs.total_byte_len, vs.major_version, vs.minor_version),
        (32, 2, 0)
    );

    // Reject vertex declaration / unaligned or unknown prefix blobs
    let mut bad_prefix = Vec::new();
    bad_prefix.extend_from_slice(&32_u32.to_le_bytes());
    bad_prefix.extend_from_slice(&0x1234_0000_u32.to_le_bytes());
    assert!(inspect_shader_blob(&bad_prefix).is_none());
}

#[test]
fn bootstrap_coordinator_enforces_single_owner_marker_and_config_seeding() {
    let dir = tempfile::tempdir().unwrap();
    let game_dir = dir.path().join("SimCity");
    let sys_dir = dir.path().join("System32");
    fs::create_dir_all(&game_dir).unwrap();
    fs::create_dir_all(&sys_dir).unwrap();

    let proxy_dll = game_dir.join("d3d9.dll");
    let simcity_exe = game_dir.join("SimCity.exe");
    fs::write(&simcity_exe, build_synthetic_pe32()).unwrap();

    // Non-SimCity caller stays disabled without creating simoder/config.toon
    let non_game = BootstrapCoordinator::new();
    let other_exe = game_dir.join("EADesktop.exe");
    let non_game_res = non_game
        .try_begin_bootstrap(&proxy_dll, &other_exe, &sys_dir)
        .unwrap();
    assert!(matches!(
        non_game_res,
        BootstrapOutcome::DisabledNonSimCityProcess { executable_name } if executable_name == "EADesktop.exe"
    ));
    assert!(!non_game.is_module_pinned());
    assert!(!dir.path().join("simoder").join("config.toon").exists());

    // Valid SimCity.exe initializes once, pins module, seeds config.toon, assesses PE32, then rejects re-entry
    let coordinator = BootstrapCoordinator::new();
    let first = coordinator
        .try_begin_bootstrap(&proxy_dll, &simcity_exe, &sys_dir)
        .unwrap();
    match first {
        BootstrapOutcome::Initialized {
            paths,
            config,
            build,
        } => {
            assert_eq!(paths.game_root, dir.path());
            assert_eq!(paths.data_root, dir.path().join("simoder"));
            assert_eq!(paths.system_d3d9_path, sys_dir.join("d3d9.dll"));
            assert!(!config.developer_console.enabled);
            assert!(paths.data_root.join("config.toon").is_file());
            assert_eq!(build.unwrap().machine, COFF_MACHINE_X86);
        }
        other => panic!("expected Initialized, got {other:?}"),
    }
    assert!(coordinator.is_requested());
    assert!(coordinator.is_module_pinned());

    assert_eq!(
        coordinator
            .try_begin_bootstrap(&proxy_dll, &simcity_exe, &sys_dir)
            .unwrap(),
        BootstrapOutcome::SkippedAlreadyRequested
    );

    // proxy.disabled marker suppresses initialization cleanly
    fs::write(
        dir.path().join("simoder").join(PROXY_DISABLED_MARKER_FILE),
        b"",
    )
    .unwrap();
    let disabled_coord = BootstrapCoordinator::new();
    let disabled_outcome = disabled_coord
        .try_begin_bootstrap(&proxy_dll, &simcity_exe, &sys_dir)
        .unwrap();
    assert!(matches!(
        disabled_outcome,
        BootstrapOutcome::DisabledByMarkerFile { .. }
    ));

    // Self-forwarding loop protection rejects proxy_dll == system_dir/d3d9.dll (including verbatim \\?\)
    let self_loop = BootstrapCoordinator::new();
    assert!(matches!(
        self_loop.try_begin_bootstrap(&sys_dir.join("d3d9.dll"), &simcity_exe, &sys_dir),
        Err(D3d9Error::InvalidInstallPath(_))
    ));
    let verbatim_sys_dll =
        Path::new(&format!(r"\\?\{}", sys_dir.join("d3d9.dll").display())).to_path_buf();
    assert!(matches!(
        BootstrapCoordinator::new().try_begin_bootstrap(&verbatim_sys_dll, &simcity_exe, &sys_dir),
        Err(D3d9Error::InvalidInstallPath(_))
    ));

    // Relative paths and '.' / '..' traversal segments are rejected cleanly.
    assert!(matches!(
        BootstrapCoordinator::new().try_begin_bootstrap(
            Path::new(r"SimCity\d3d9.dll"),
            &simcity_exe,
            &sys_dir
        ),
        Err(D3d9Error::InvalidInstallPath(_))
    ));
    let dotted = sys_dir.join(".").join("d3d9.dll");
    assert!(matches!(
        BootstrapCoordinator::new().try_begin_bootstrap(&dotted, &simcity_exe, &sys_dir),
        Err(D3d9Error::InvalidInstallPath(_))
    ));
    let parent_trav = sys_dir.join("..").join("System32").join("d3d9.dll");
    assert!(matches!(
        BootstrapCoordinator::new().try_begin_bootstrap(&parent_trav, &simcity_exe, &sys_dir),
        Err(D3d9Error::InvalidInstallPath(_))
    ));
}

struct TestNativeAddon;

impl NativeModuleCallbacks for TestNativeAddon {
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
        SdResult::Ok
    }
}

/// Native addon whose admission can fail while its drain is still busy (in-flight callback stand-in).
struct FailedAdmissionAddon {
    busy_on_drain: Arc<AtomicBool>,
    fail_admission: Arc<AtomicBool>,
}

impl NativeModuleCallbacks for FailedAdmissionAddon {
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
        if self.fail_admission.load(Ordering::SeqCst) {
            SdResult::OperationFailed
        } else {
            SdResult::Ok
        }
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

extern "system" fn mock_d3d9_create(sdk_version: u32) -> usize {
    (sdk_version as usize) + 0x1000
}

#[test]
fn integrated_runtime_unites_all_subsystems_and_forwarding_table_dispatches_d3d9_factory() {
    let dir = tempfile::tempdir().unwrap();
    let game_dir = dir.path().join("SimCity");
    let sys_dir = dir.path().join("System32");
    fs::create_dir_all(&game_dir).unwrap();
    fs::create_dir_all(&sys_dir).unwrap();

    let proxy_dll = game_dir.join("d3d9.dll");
    let simcity_exe = game_dir.join("SimCity.exe");
    fs::write(&simcity_exe, build_synthetic_pe32()).unwrap();

    let runtime = IntegratedSimoderRuntime::new();
    let outcome = runtime
        .boot(&proxy_dll, &simcity_exe, &sys_dir, 1000)
        .unwrap();
    assert!(matches!(outcome, BootstrapOutcome::Initialized { .. }));

    // Verify DiagnosticLogPipeline captured the startup event.
    let batch = runtime
        .logs()
        .drain_batch(1010, DeveloperConsoleConfig::default());
    assert_eq!(batch.file_records.len(), 1);
    assert!(
        batch.file_records[0]
            .message
            .contains("Simoder runtime initialized")
    );

    // Verify CrashHandlerCoordinator and ModManager were initialized.
    runtime.with_crash_handler_mut(|ch| assert!(ch.is_some()));
    runtime.with_mod_manager_mut(|mm| assert!(mm.is_some()));

    // Verify decoupled HostToolRegistry works inside the integrated runtime.
    runtime.with_tool_registry_mut(|reg| {
        reg.register_tool(
            ModToolDescriptor {
                owner_mod_id: "example.road-helper".into(),
                owner_generation: 1,
                name: "status".into(),
                description: "Read road helper status.".into(),
                input_schema: serde_json::json!({"type": "object"}),
                output_schema: None,
                required_grants: vec![],
                annotations: ModToolAnnotations::read_only(true),
            },
            Arc::new(|_| Ok(serde_json::json!({"ok": true}))),
        )
        .unwrap();
        assert_eq!(reg.list_tools().len(), 1);
    });

    // Verify ABI v2 native module admission is blocked (`SdResult::NotReady`) until `simoder.base` is verified.
    let sha = "b".repeat(64);
    let reg = NativeModuleRegistration {
        module_id: "simoder.devtools.mcp".into(),
        expected_sha256: sha.clone(),
        observed_sha256: sha,
        source_size_bytes: 128 * 1024,
        mapped_image_bytes: 256 * 1024,
        native_trust_approved: true,
    };
    assert_eq!(
        runtime.load_and_admit_native_module(&reg, Arc::new(TestNativeAddon)),
        Err(SdResult::NotReady)
    );

    // Install and verify mandatory `simoder.base` Luau entrypoint, then promote readiness and admit.
    let mods_dir = dir.path().join("mods");
    let base_scripts_dir = mods_dir.join("simoder.base").join("scripts");
    fs::create_dir_all(&base_scripts_dir).unwrap();
    fs::write(
        base_scripts_dir.join("init.luau"),
        "return { ready = true }",
    )
    .unwrap();
    fs::write(
        mods_dir.join("simoder.base").join("mod.toml"),
        "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
         [metadata]\nid = \"simoder.base\"\nname = \"Simoder Base\"\nversion = \"0.2.0\"\n\n\
         [scripts]\nlanguage = \"luau\"\nentry = \"scripts/init.luau\"\n",
    )
    .unwrap();
    assert_eq!(
        runtime.initialize_mods_and_base(&mods_dir, dir.path(), true),
        Ok(true)
    );

    let owner = runtime
        .load_and_admit_native_module(&reg, Arc::new(TestNativeAddon))
        .unwrap();
    runtime.with_native_host_mut(|host| {
        assert_eq!(
            host.generation_state(owner),
            Some(NativeModuleScopeState::Active)
        );
    });
    assert_eq!(runtime.shutdown_native_module(owner, true), SdResult::Ok);
    runtime.with_native_host_mut(|host| {
        assert_eq!(host.lifecycle_state(), SdLifecycleState::Stopped);
    });

    // Verify D3d9ForwardingTable dispatches Direct3DCreate9 cleanly.
    let forwarder = D3d9ForwardingTable::new();
    assert_eq!(forwarder.invoke_create9(32), 0);
    forwarder.set_create9_target(Some(mock_d3d9_create));
    assert_eq!(forwarder.invoke_create9(32), 0x1020);
    assert_eq!(forwarder.factory_call_count(), 2);
    assert_eq!(forwarder.last_sdk_version(), 32);
}

#[test]
fn failed_native_admission_queues_cleanup_and_retries_before_the_next_admission() {
    let dir = tempfile::tempdir().unwrap();
    let game_dir = dir.path().join("SimCity");
    let sys_dir = dir.path().join("System32");
    fs::create_dir_all(&game_dir).unwrap();
    fs::create_dir_all(&sys_dir).unwrap();
    let proxy_dll = game_dir.join("d3d9.dll");
    let simcity_exe = game_dir.join("SimCity.exe");
    fs::write(&simcity_exe, build_synthetic_pe32()).unwrap();
    let runtime = IntegratedSimoderRuntime::new();
    assert!(matches!(
        runtime
            .boot(&proxy_dll, &simcity_exe, &sys_dir, 1000)
            .unwrap(),
        BootstrapOutcome::Initialized { .. }
    ));
    let mods_dir = dir.path().join("mods");
    let base_scripts_dir = mods_dir.join("simoder.base").join("scripts");
    fs::create_dir_all(&base_scripts_dir).unwrap();
    fs::write(
        base_scripts_dir.join("init.luau"),
        "return { ready = true }",
    )
    .unwrap();
    fs::write(
        mods_dir.join("simoder.base").join("mod.toml"),
        "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
         [metadata]\nid = \"simoder.base\"\nname = \"Simoder Base\"\nversion = \"0.2.0\"\n\n\
         [scripts]\nlanguage = \"luau\"\nentry = \"scripts/init.luau\"\n",
    )
    .unwrap();
    assert_eq!(
        runtime.initialize_mods_and_base(&mods_dir, dir.path(), true),
        Ok(true)
    );

    let sha = "c".repeat(64);
    let reg = NativeModuleRegistration {
        module_id: "simoder.failed-addon".into(),
        expected_sha256: sha.clone(),
        observed_sha256: sha,
        source_size_bytes: 64 * 1024,
        mapped_image_bytes: 128 * 1024,
        native_trust_approved: true,
    };
    let busy = Arc::new(AtomicBool::new(true));
    let fail_admission = Arc::new(AtomicBool::new(true));
    let callbacks: Arc<dyn NativeModuleCallbacks> = Arc::new(FailedAdmissionAddon {
        busy_on_drain: Arc::clone(&busy),
        fail_admission: Arc::clone(&fail_admission),
    });

    // First admission fails; cleanup drain is Busy so the owner is queued for retry.
    assert_eq!(
        runtime.load_and_admit_native_module(&reg, Arc::clone(&callbacks)),
        Err(SdResult::OperationFailed)
    );
    // While the callback is still in flight the retry stays Busy and re-preparing the same mod_id
    // is rejected as Conflict (the old generation is still Stopping).
    assert_eq!(
        runtime.load_and_admit_native_module(&reg, Arc::clone(&callbacks)),
        Err(SdResult::Conflict)
    );

    // Once the callback finishes, the next admission retries the queued cleanup drain (Drained)
    // and admits the same mod_id again without a restart.
    busy.store(false, Ordering::SeqCst);
    fail_admission.store(false, Ordering::SeqCst);
    let owner = runtime
        .load_and_admit_native_module(&reg, Arc::clone(&callbacks))
        .expect("queued failed-admission cleanup retries before the next admission");
    assert_eq!(runtime.shutdown_native_module(owner, true), SdResult::Ok);
}

#[test]
fn in_memory_dbpf_builder_deduplicates_overrides_and_bypasses_signature() {
    use simoder_d3d9::build_in_memory_dbpf_bytes;
    use simoder_mods::{
        ActiveRawResource, PackageMetadataVerdict, RawResourceOperation,
        inspect_package_bytes_metadata_policy,
    };

    let resources = vec![
        ActiveRawResource {
            owner: "mod.a".into(),
            id: "00B1B104:09878A01:00000000F1447010".into(),
            operation: RawResourceOperation::Add,
            sha256: "0".repeat(64),
            bytes: b"older".to_vec(),
        },
        ActiveRawResource {
            owner: "mod.b".into(),
            id: "00b1b104:09878a01:00000000f1447010".into(),
            operation: RawResourceOperation::Replace,
            sha256: "1".repeat(64),
            bytes: b"newer-override".to_vec(),
        },
        ActiveRawResource {
            owner: "mod.b".into(),
            id: "2F7D0004:00000000:00000000F1447002".into(),
            operation: RawResourceOperation::Add,
            sha256: "2".repeat(64),
            bytes: b"png-bytes".to_vec(),
        },
    ];

    let dbpf_bytes = build_in_memory_dbpf_bytes(&resources).unwrap();
    assert_eq!(
        inspect_package_bytes_metadata_policy(&dbpf_bytes).unwrap(),
        PackageMetadataVerdict::BypassSignature
    );
}

#[test]
fn region_mods_matrix_resolves_region_on_global_off_and_region_off_global_on() {
    use simoder_mods::{MOD_MANIFEST_FILE_NAME, sha256_bytes};

    let dir = tempfile::tempdir().unwrap();
    let game_root = dir.path();
    let mods_dir = game_root.join("mods");
    let simoder_dir = game_root.join("simoder");
    fs::create_dir_all(&mods_dir).unwrap();
    fs::create_dir_all(&simoder_dir).unwrap();

    // Seed two Schema 3 raw-resources mods: mod.a (globally OFF) and mod.b (globally ON).
    for (id, payload_bytes) in [
        ("example.region-only", b"region-only-bytes".as_slice()),
        ("example.global-mod", b"global-mod-bytes".as_slice()),
    ] {
        let mdir = mods_dir.join(id);
        fs::create_dir_all(mdir.join("assets")).unwrap();
        fs::write(mdir.join("assets/res.bin"), payload_bytes).unwrap();
        let sha = simoder_core::hex::encode(sha256_bytes(payload_bytes));
        let tgi_inst = if id == "example.region-only" {
            "0000000000000001"
        } else {
            "0000000000000002"
        };
        fs::write(
            mdir.join(MOD_MANIFEST_FILE_NAME),
            format!(
                "schemaVersion = 3\ncontract = \"simoder.raw-resources\"\n\
                 requiredCapabilities = [\"resource.register\"]\n\n\
                 [metadata]\nid = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\n\n\
                 [[resources]]\nid = \"00B1B104:09878A01:{tgi_inst}\"\noperation = \"add\"\n\
                 sha256 = \"{sha}\"\nsize = {}\npayload = \"assets/res.bin\"\n",
                payload_bytes.len()
            ),
        )
        .unwrap();
    }

    let runtime = IntegratedSimoderRuntime::new();
    let simcity_dir = game_root.join("SimCity");
    let sys_dir = game_root.join("sys");
    fs::create_dir_all(&simcity_dir).unwrap();
    fs::create_dir_all(&sys_dir).unwrap();
    let exe = simcity_dir.join("SimCity.exe");
    let proxy_dll = simcity_dir.join("d3d9.dll");
    fs::write(&exe, build_synthetic_pe32()).unwrap();
    fs::write(&proxy_dll, b"MZ").unwrap();
    fs::write(sys_dir.join("d3d9.dll"), b"MZ").unwrap();
    let _ = runtime.boot(&proxy_dll, &exe, &sys_dir, 1000).unwrap();
    runtime.with_mod_manager_mut(|maybe| {
        let mgr = maybe.unwrap();
        mgr.initialize().unwrap();
        mgr.set_enabled("example.global-mod", true).unwrap();
    });

    // Region A: enable `example.region-only` (global OFF), disable `example.global-mod` (global ON).
    runtime
        .set_region_mod_enabled("region-alpha", "example.region-only", true)
        .unwrap();
    runtime
        .set_region_mod_enabled("region-alpha", "example.global-mod", false)
        .unwrap();

    // Global & Region B must remain completely unaffected.
    assert!(!runtime.effective_mod_enabled(None, "example.region-only"));
    assert!(runtime.effective_mod_enabled(None, "example.global-mod"));
    assert!(!runtime.effective_mod_enabled(Some("region-beta"), "example.region-only"));
    assert!(runtime.effective_mod_enabled(Some("region-beta"), "example.global-mod"));

    // Region A must flip both overrides cleanly.
    assert!(runtime.effective_mod_enabled(Some("region-alpha"), "example.region-only"));
    assert!(!runtime.effective_mod_enabled(Some("region-alpha"), "example.global-mod"));

    let global_res = runtime.effective_active_raw_resources(None);
    assert_eq!(global_res.len(), 1);
    assert_eq!(global_res[0].owner, "example.global-mod");

    let region_a_res = runtime.effective_active_raw_resources(Some("region-alpha"));
    assert_eq!(region_a_res.len(), 1);
    assert_eq!(region_a_res[0].owner, "example.region-only");
    assert_eq!(region_a_res[0].bytes, b"region-only-bytes");
}

#[test]
fn app_window_applicator_preserves_split_view_width_and_renders_native_fallbacks() {
    let rt = rquickjs::Runtime::new().unwrap();
    let ctx = rquickjs::Context::full(&rt).unwrap();
    let app_js = include_str!("fixtures/legacy_dom_applicator.js");

    ctx.with(|ctx| {
        let setup = r#"
            var window = globalThis;
            window.__simoderMockPhase = "app.window";
            window.__notifiedCount = 0;
            window.__simoderNotifyEvent = function () { window.__notifiedCount += 1; };
            function makeEl(tag) {
                var el = {
                    tagName: String(tag || "div").toUpperCase(),
                    nodeType: 1,
                    id: "",
                    className: "",
                    style: {},
                    attrs: {},
                    children: [],
                    childNodes: [],
                    parentNode: null,
                    textContent: "",
                    value: "",
                    type: "",
                    disabled: false,
                    maxLength: 0,
                    setAttribute: function (k, v) { this.attrs[k] = String(v); },
                    getAttribute: function (k) { return Object.prototype.hasOwnProperty.call(this.attrs, k) ? this.attrs[k] : null; },
                    removeAttribute: function (k) { delete this.attrs[k]; },
                    appendChild: function (c) {
                        c.parentNode = this;
                        this.children.push(c);
                        this.childNodes.push(c);
                        this.firstChild = this.children[0] || null;
                        return c;
                    },
                    insertBefore: function (c, ref) {
                        c.parentNode = this;
                        var idx = this.children.indexOf(ref);
                        if (idx === -1) return this.appendChild(c);
                        this.children.splice(idx, 0, c);
                        this.childNodes.splice(idx, 0, c);
                        this.firstChild = this.children[0] || null;
                        return c;
                    },
                    removeChild: function (c) {
                        var idx = this.children.indexOf(c);
                        if (idx !== -1) { this.children.splice(idx, 1); this.childNodes.splice(idx, 1); }
                        c.parentNode = null;
                        this.firstChild = this.children[0] || null;
                        return c;
                    },
                    contains: function (other) {
                        if (other === this) return true;
                        for (var i = 0; i < this.children.length; i += 1) {
                            if (this.children[i].contains && this.children[i].contains(other)) return true;
                        }
                        return false;
                    },
                    querySelectorAll: function (sel) {
                        var out = [];
                        var cls = sel.charAt(0) === "." ? sel.slice(1) : null;
                        var attr = sel === "[data-simoder-slot]" ? "data-simoder-slot" : null;
                        function walk(n) {
                            if (attr && n.getAttribute && n.getAttribute(attr) !== null) out.push(n);
                            if (cls && n.className && (" " + n.className + " ").indexOf(" " + cls + " ") !== -1) out.push(n);
                            for (var i = 0; i < (n.children || []).length; i += 1) walk(n.children[i]);
                        }
                        walk(this);
                        return out;
                    },
                    querySelector: function (sel) { return this.querySelectorAll(sel)[0] || null; }
                };
                return el;
            }
            var body = makeEl("body");
            var head = makeEl("head");
            var document = {
                body: body,
                head: head,
                documentElement: { clientWidth: 1040, clientHeight: 700 },
                createElement: function (tag) { return makeEl(tag); },
                getElementById: function (id) {
                    var found = null;
                    function walk(n) {
                        if (n.id === id) { found = n; return; }
                        for (var i = 0; i < (n.children || []).length; i += 1) walk(n.children[i]);
                    }
                    walk(head);
                    if (!found) walk(body);
                    return found;
                },
                querySelectorAll: function (sel) { return body.querySelectorAll(sel); },
                querySelector: function (sel) { return body.querySelector(sel); },
                addEventListener: function () {}
            };
            window.document = document;
        "#;
        ctx.eval::<(), _>(setup).unwrap();
        let apply_fn: rquickjs::Function = ctx.eval(app_js.trim().trim_end_matches(';')).unwrap();

        let packet = serde_json::json!({
            "op": "sync",
            "revision": 1,
            "reloadGen": 0,
            "patches": [{
                "patchId": "appwin.gallery",
                "ownerModId": "simoder.ui_gallery",
                "ownerGeneration": 1,
                "view": "app.window",
                "slot": "window.root",
                "op": "append",
                "node": {
                    "kind": "split_view",
                    "id": "gal_split",
                    "width": 240,
                    "children": [
                        {
                            "kind": "panel",
                            "children": [
                                { "kind": "input", "id": "gal_search", "source": "0x3C432A3C#226152775", "value": "abc", "action": "search" }
                            ]
                        },
                        {
                            "kind": "panel",
                            "children": [
                                { "kind": "game_layout", "id": "gal_std_btn", "value": "0x17A4BA99#241725112", "tone": "native", "label": "Reset", "action": "reset" },
                                { "kind": "tabs", "id": "gal_tabs", "source": "0x14AB4FC4#242222015", "value": "t1", "action": "tab", "children": [
                                    { "kind": "tab", "id": "t1", "label": "One" },
                                    { "kind": "tab", "id": "t2", "label": "Two" }
                                ] }
                            ]
                        }
                    ]
                }
            }],
            "gameLayouts": {
                "0x17A4BA99#241725112": {
                    "type": "cButton",
                    "controlID": 241725112,
                    "width": 120,
                    "height": 28,
                    "drawable": { "type": 5, "cssStyles": ["ButtonNormal", "ButtonOver", "ButtonDown", "ButtonDisabled"] },
                    "children": [{ "type": "cText", "left": 8, "top": 4, "width": 104, "height": 20, "textStyle": "Header_12_Center_Upper", "text": "Template" }]
                },
                "0x14AB4FC4#242222015": {
                    "type": "cButton",
                    "controlID": 242222015,
                    "width": 193,
                    "height": 28,
                    "drawable": { "type": 2, "images": ["Graphics/Common/Buttons/Button_Tab_Horizontal_Normal.png"] },
                    "children": [{ "type": "cText", "left": 0, "top": 8, "width": 193, "height": 14, "textStyle": "Header_12_Center_Upper", "text": "Tab" }]
                },
                "0x3C432A3C#226152775": {
                    "type": "cTextInput",
                    "controlID": 226152775,
                    "width": 320,
                    "height": 30,
                    "textInputStyle": "feTextInput",
                    "textStyle": "Body_15_CR_Vmid_Blue"
                }
            }
        });

        let reply_raw: String = apply_fn.call((packet.to_string(),)).unwrap();
        let reply: serde_json::Value = serde_json::from_str(&reply_raw).unwrap();
        assert_eq!(reply["ok"], true, "applyPatch failed: {reply_raw}");

        let check_js = r#"
            (function () {
                function hasUnavailable(n) {
                    if (!n) return false;
                    if (String(n.textContent || "").indexOf("Native game control unavailable") !== -1) return true;
                    for (var i = 0; i < (n.children || []).length; i += 1) {
                        if (hasUnavailable(n.children[i])) return true;
                    }
                    return false;
                }
                var split = document.querySelector(".simoder-split-view");
                var drawer = document.querySelector(".simoder-split-drawer-wrap");
                var content = document.querySelector(".simoder-split-content-wrap");
                var inputs = document.querySelectorAll(".simoder-native-input");
                var btns = document.querySelectorAll(".simoder-native-control");
                if (hasUnavailable(document.body)) return "UNAVAILABLE";
                if (!split || split.style.width !== "100%") return "BAD_SPLIT_WIDTH:" + (split && split.style.width);
                if (!drawer || drawer.style.width !== "240px") return "BAD_DRAWER:" + (drawer && drawer.style.width);
                if (!content || content.style.left !== "240px") return "BAD_CONTENT:" + (content && content.style.left);
                if (inputs.length !== 1 || inputs[0].value !== "abc") return "BAD_INPUT:" + inputs.length;
                if (btns.length < 3) return "BAD_NATIVE_BTNS:" + btns.length;
                btns[0].children[0].onclick();
                return window.__notifiedCount > 0 ? "OK" : "NO_NOTIFY";
            })()
        "#;
        let check_res: String = ctx.eval(check_js).unwrap();
        assert_eq!(check_res, "OK");

        let reply2_raw: String = apply_fn.call((r#"{"op":"observe"}"#,)).unwrap();
        let reply2: serde_json::Value = serde_json::from_str(&reply2_raw).unwrap();
        assert_eq!(reply2["ok"], true);
        let events: String = ctx.eval("JSON.stringify(window.__simoderUiHost.events)").unwrap();
        assert!(events.contains("\"targetId\":\"gal_std_btn\""), "events={events}");
        assert!(events.contains("\"action\":\"reset\""), "events={events}");
    });
}

#[cfg(all(windows, debug_assertions))]
unsafe extern "C" {
    fn simoder_d3d9_proxy_alias_selftest() -> i32;
    fn simoder_d3d9_proxy_alias_bench(hash_lookup: i32, iterations: u32) -> i32;
}

/// The O(1) shader-alias index must keep the previous linear-scan semantics: chained/cyclic
/// translation, stage separation, first-wins duplicate keys, fail-closed batches, address-reuse
/// cleanup and eight-hop bound. The selftest runs inside the compiled C adapter (`d3d9_frame.c`).
#[cfg(all(windows, debug_assertions))]
#[test]
fn c_shader_alias_index_preserves_linear_scan_semantics() {
    // SAFETY: The C self-test only exercises the process-local static alias table; it performs no
    // COM, memory or game interaction.
    let code = unsafe { simoder_d3d9_proxy_alias_selftest() };
    assert_eq!(
        code, 1,
        "C shader-alias self-test failed at d3d9_frame.c line {code}"
    );
}

/// Microbenchmark for the O(1) alias hash index versus the previous linear scan over a full
/// 1024-entry table. Run explicitly with `--ignored --nocapture`; this is evidence, not a gate.
#[cfg(all(windows, debug_assertions))]
#[test]
#[ignore = "microbenchmark; run with --ignored --nocapture"]
fn c_shader_alias_hash_lookup_benchmark() {
    const ITERATIONS: u32 = 200_000;
    // Warm the code path and confirm both lookup modes resolve the same count.
    let _ = unsafe { simoder_d3d9_proxy_alias_bench(1, 1_000) };
    let start = std::time::Instant::now();
    let linear = unsafe { simoder_d3d9_proxy_alias_bench(0, ITERATIONS) };
    let linear_elapsed = start.elapsed();
    let start = std::time::Instant::now();
    let hashed = unsafe { simoder_d3d9_proxy_alias_bench(1, ITERATIONS) };
    let hash_elapsed = start.elapsed();
    assert_eq!(linear, ITERATIONS as i32);
    assert_eq!(hashed, ITERATIONS as i32);
    let linear_ns = linear_elapsed.as_nanos() as f64 / f64::from(ITERATIONS);
    let hash_ns = hash_elapsed.as_nanos() as f64 / f64::from(ITERATIONS);
    println!(
        "alias lookup (1024 entries): linear={linear_ns:.1} ns/lookup hash={hash_ns:.1} ns/lookup speedup={:.2}x",
        linear_ns / hash_ns
    );
}
