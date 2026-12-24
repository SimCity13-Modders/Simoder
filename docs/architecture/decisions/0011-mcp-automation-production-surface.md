# ADR-0011: MCP automation host as a production surface

## Status

Accepted. Approved by the Product Owner for the Alpha 0.4 release, as required by the
Alpha 0.4 documentation and release-surface audit. No additional approval date or
record is asserted here; the Product Owner's release approval is the authority for this
exception.

Supersedes the project's default rule that developer/authoring surfaces riding in the
shipped DLL must sit behind a Cargo feature that is off in release. It does not relax
that rule for any other surface.

## Context

The Product Owner requires that MCP work after a normal installation of the optional MCP
mod, without building a different Simoder artifact: no compile-time flag may gate product
functionality. The release distribution is one integrated x86 `d3d9.dll` built from the
default feature set.

Before this decision, the automation host (semantic host table v7, owner-bound
game operations, D3D9 frame capture, consent store and automation scope) lived behind the
`simoder-d3d9/game-automation` Cargo feature. A default release build therefore advertised
semantic table v5 with both operation callbacks unset, and the separately installed MCP
DevTool mod could not perform game operations. The feature was a compile-time split of
product behavior, not a security boundary: the actual boundary is runtime opt-in through
the strict `automation` scope in `simoder/config.toon` (or the exact
`SIMODER_AUTOMATION_SANDBOX` target), the owner/client grant, the consent store and
per-request admission checks.

## Decision

1. **The generic MCP automation host is product functionality in every build.** The semantic
   host table is published at `version = 7` with both `game_operation` and
   `scoped_game_operation` populated in every build, including the production x86 `d3d9.dll`.
   The host automation surface — game-operation router, frame capture, consent store and
   automation scope — is compiled unconditionally; there is no `game-automation` Cargo
   feature and no reduced production profile.
2. **Protocol, transport, tools and the native DLL remain a separate optional DevTools mod.**
   The MCP protocol, transport, tool registry and `simoder_mcp.dll` live in
   `Simoder-DevTools-MCP` (public repository `SimCity13-Modders/Simoder-MCP`). No MCP server,
   DevTools executable or always-running bootstrap belongs in the Simoder game payload.
   Installing and trusting the native MCP mod is what exposes MCP; Simoder only provides the
   generic automation ability it consumes.
3. **Runtime authorization remains the security boundary.** The automation table is off by
   default (`sandbox: false`), rejects unknown fields, and requires an explicit operator-armed
   scope. Mutations additionally require the current owner/client grant, consent decisions and
   per-request admission checks. The automation host does not grant itself authority.
4. **Diagnostic probes are not Cargo features.** The former developer-only probe features
   (`rt-dump`, `engine-hook-probe`, `surface-lane-probe`, `zoning-grid-probe`, `layer-probe`)
   were removed under FLG-06; `layer-streaming` was removed as speculative under HYG-01 (see the
   ADR-0008 amendment). Simoder exposes generic inert seams and a separate diagnostic mod arms
   them at runtime ([ADR-0014](0014-diagnostic-seams.md)); no probe behavior runs in a default
   session and no `--features` diagnostic build exists.
5. **One release command.** The production artifact is built with the default release command
   (`cargo build --release --target i686-pc-windows-msvc -p simoder-d3d9 --offline`).
   Documentation must not instruct readers to build a special automation-enabled DLL; host
   status reports `features.gameAutomation: true` and semantic table version 7 on every build.

## Alternatives and consequences

| Alternative | Assessment |
| --- | --- |
| Keep `game-automation` off by default and document a special diagnostic build | Rejected: contradicts the Product Owner's no-compile-flag requirement; a normal MCP installation would be observation-only. |
| Move the automation host into the MCP mod DLL | Rejected: game-operation routing, owner-bound transitions, capture and consent are generic host primitives shared by mods/DevTools and belong in the host interaction surface, not in one tool repository. |
| Make the automation host always present and rely on runtime opt-in for safety | Selected: matches the existing `automation` scope, grant and consent model; compile-time absence has no security value when the trust boundary is the armed scope. |

- The production DLL now always contains the generic automation surface. Release validation
  and tests must exercise that default build and assert the advertised semantic table version
  and `gameAutomation` feature flag instead of treating a feature build as the full profile.
- This is a recorded product-surface exception of the same kind as
  [ADR-0009](0009-renderer-bridge-release-surface.md) for the renderer bridge: the surface is
  release-enabled because it is product capability, with strict runtime opt-in and guardrails.
- Documentation, architecture contracts and the Definition of Done treat the automation host
  as product functionality; the feature name is removed, so a stale `--features game-automation`
  build fails loudly rather than silently producing a reduced artifact.
- MCP protocol/client changes, MCP runtime acceptance and the public Beta compatibility
  commitment remain separate work owned by the MCP repository and release process.

## References

- [ADR-0001: Native MCP DevTool](0001-mcp-native-devtool.md) (amendment: automation host surface ships in every build)
- [ADR-0009: Release-enabled renderer bridge](0009-renderer-bridge-release-surface.md)
- [MCP DevTool architecture](../mcp-devtool.md)
- [Native module boundary](../native-module-boundary.md)
- [Release hygiene](../release-hygiene.md)
- [Definition of Done](../../ai/definition-of-done.md)
- `crates/simoder-d3d9/Cargo.toml` (no `game-automation` feature and no diagnostic probe
  features; default release build)
- `crates/simoder-d3d9/src/win32_semantic_abi.rs` (unconditional semantic table version 7
  and both callbacks)
