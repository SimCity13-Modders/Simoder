# Simoder Alpha 0.4.0 — announcement

**Alpha 0.4 turns Simoder from a runtime into a moddable city-and-region platform.**

## Highlights

- **Regions declared by mods (Schema 4).** Mods carry plain `region.toml`/`city.toml` and lossless PNG fields; Simoder validates, allocates and mounts them at startup and applies enable/disable live. The public Examples set now ships the migrated 8 km **SuperFlat** region and region-engine probes; the unfinished Poznań region is not published.
- **One mod API for every runtime.** Base-hosted Luau, standalone Luau, JavaScript/TypeScript and native modules share `api.renderer` and generic `api.uiActions` (R-05), backed by the same host capabilities and native `SdRendererApiV1` / `SdUiActionsApiV1` tables.
- **Trusted, host-owned mod updates.** A host Provider abstraction (GitHub release provider) verifies release SHA-256 digests, stages updates and swaps atomically with rollback. Simoder-Base provides the update UI and manual fallback; it no longer downloads or installs anything itself.
- **Diagnostics moved to a separate mod.** The five probe Cargo features are gone from the runtime; slice 2 and the `rt-dump` capture port now live in `Simoder-Diagnostics` (`layer_scaling`, `hook_profile`, `render_capture` + five read-only tools).
- **Automation with MCP.** The production MCP automation host is compiled into every build and covers session/lifecycle, regions, renderer, settings, UI inspection and capture. Camera movement, tool selection and world inspection are available; direct click/drag/build interactions remain tracked as an Alpha follow-up.
- **SkipIntro stays optional automation.** The `intro.skip` capability and `simcity_skip_intro` MCP tool remain in Base and work without any mod; `Simoder-SkipIntro` v1.1.0 automates that action on enable.
- **Release-ready ecosystem.** Simoder, SDK, Examples, MCP, DevTools, Base, UI-Gallery, SkipIntro, UI-Inspector, Diagnostics and Authoring are MIT-licensed with the shared sponsor file; Alpha CI is green on the public Alpha branches.

## Candidate artifact

- `d3d9.dll` — 18,895,360 bytes, x86 release, SHA-256 `6B8C9E21C884EE87B16EF15E5B57FAF0A124B8A46125B5A3493ACAD3FC0B8876`.

## Availability and known limitations

- Alpha branches (`alpha-v0.4.0`) are on GitHub; public `main` remains at the pre-release commit pending explicit approval.
- Live re-acceptance of this final artifact and a live release-asset update install are NOT_RUN; Diagnostics slice-2 live checks and MCP world-interaction tools remain open. See `release-notes-0.4.0.md` and the changelog for the full list.
