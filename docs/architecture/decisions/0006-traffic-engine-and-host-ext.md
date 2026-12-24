# ADR-0006: Native `SdHostExtV2`, `SdVehicleDtUpdateApi`, and Two-Mod Traffic Split

- **Status:** Accepted and implemented.
- **Date:** 2026-12-13.

## Context

Gameplay traffic fixes (FPS-independent `micro_step` vehicle integration, `v4_2b` smart signals/routing,
`hyst_replan`, `stopline_nudge`, `lane_opt`) originally lived inside a monolithic native research
DLL (`sc13-traffic-helper`). Embedding mod-specific fix algorithms inside `Simoder` violates the
platform/mod responsibility boundary, while running thousands of per-vehicle updates per frame through
Luau callbacks would degrade FPS.

Meanwhile, standalone native mods (`sc13.traffic-fix` and `sc13.traffic-research`) both need safe
attributed logging, host-managed path discovery, and cooperative sharing of
`cTransportVehicle::DtUpdate` (vtable slot 8, `0x00D2_6BA4`).

## Decision

1. **Keep Fix Logic Out of `Simoder`**:
   - `Simoder` hosts only the generic `TrafficSeam` retail catalogue (`hooks::domains::traffic`) and
     additive native host services (`SdHostExtV2` + `SdVehicleDtUpdateApi`). Zero mod-specific
     fix algorithms or `api.traffic` capabilities reside in `simoder_d3d9.dll`.

2. **Additive Native Host Extension (`SdHostExtV2` + `SdVehicleDtUpdateApi`)**:
   - Without altering the frozen ABI 2.0/2.1 baseline (`SdHostApiV2`, `SdModuleDescriptorV2`,
     `SD_CONTRACT_SHA256`), `Simoder` probes `SimoderModule_SetHostExtV2` before `PrepareV2`
     (`native_host_ext.rs`).
   - `SdHostExtV2` supplies attributed logging (`log_message`), verified directory queries
     (`query_mod_path`), and `SdVehicleDtUpdateApi` (`native_vehicle_hook.rs`), a host-owned
     shared pre/post callback chain around `cTransportVehicle::DtUpdate`.

3. **Two-Mod Split Boundary**:
   - **Production fix mod (`sc13.traffic-fix`)**: lean Native ABI 2.1 `.dll` mod containing only the
     FPS-independent vehicle physics and routing/signal fixes (`config.toml`), with zero research bloat.
   - **Research mod (`sc13.traffic-research`)**: separate Native ABI 2.1 `.dll` mod holding
     `traffic-solver`/`rayon`, `od_persist`, `bus_declump`, telemetry probes, and experiment
     harnesses, defaulting to `observe-only`.

## Consequences

- `Simoder` stays strictly fix-agnostic and free of mod-specific traffic heuristics.
- Both `sc13.traffic-fix` and `sc13.traffic-research` coexist safely on `cTransportVehicle::DtUpdate`
  via `SdVehicleDtUpdateApi` without contending on vtable slot 8.
