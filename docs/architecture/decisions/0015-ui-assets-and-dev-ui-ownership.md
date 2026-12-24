# ADR-0015 — UI asset composition and Dev UI overlay ownership

- **Status:** Accepted (implemented for BND-08/HYG-13; BND-09 release-off gate with documented residual)
- **Date:** 2026-12-24
- **Owners:** Simoder host (raw asset primitives), Simoder-Base UI (presentation/composition)
- **Related:** ADR-0005 (raw data vs presentation), ADR-0012 (host interface/UI split), ADR-0014 (diagnostic seams)

## Context

Audit findings BND-08, BND-09 and HYG-13 identified that the DLL owned stylesheet
sanitization, gradient conversion, URL rewriting/inlining, `@font-face` generation and recursive
`.layout` inlining, and compiled the direct-DOM `[dev_ui]` developer overlay pipeline into every
shipped build. The ownership model assigns UI abstraction/presentation semantics to Simoder-Base
and developer surfaces to DevTools/Diagnostics or a release-off feature. HYG-13 additionally
required replacing literal substring scanning of CSS with a real tokenizer/parser and allowlist
validation.

## Decision

### BND-08 — raw host asset delivery, Base composition

- **Host (`simoder-d3d9::app_windows::game_assets`)** owns only the bounded, read-only
  `SimCityData/*.package` index and raw delivery: stylesheet source text by instance, raw
  OpenType/TrueType bytes, raw image/asset bytes by allowlisted virtual path, raw `.layout` JSON
  resources plus the reference mapping, and the compiled `window.scrui` runtime. It no longer
  sanitizes CSS, converts gradients, rewrites/inlines URLs, parses fonts, generates `@font-face`
  rules or inlines `.layout` modules.
- **Simoder-Base UI (`ui/src/applicator/game-assets/`)** owns all composition and policy: CSS
  tokenization/allowlist sanitization, gradient conversion, autogen class filtering, URL
  rewriting/inlining, OpenType descriptor parsing and `@font-face` generation, `#controlID`
  selection and recursive `layoutPath` inlining with cycle/depth/node bounds.
- **Wire contract:** sync packets carry `gameCssRaw` (`mode`, raw stylesheets, raw fonts, raw
  assets) and `gameLayoutsRaw` (`references`, raw `resources`). Base returns
  `gameAssetsRequestV1` describing the raw stylesheets/fonts/assets it needs. The EAWebKit
  launcher loop performs a bounded multi-pass handshake (request raw CSS/fonts, then request
  missing inline assets, then inject). AppWindow/WebView2 fetches raw rewrite-mode assets from
  the host endpoint `/game/raw/assets.json?mode=rewrite&stylesheets=...&fonts=1`; the shell no
  longer links a host-composed `/game/css/bundle.css`. The legacy `gameCss`/`gameLayouts` packet
  fields remain accepted for older renderers and frozen legacy-renderer fixtures only; production
  host paths never populate them.
- `/Layouts/...` serves the raw layout root; `/game/font/...` and `/game/asset/...` remain raw
  delivery endpoints.

### HYG-13 — allowlist CSS tokenizer in the CSS owner

Because CSS handling moved to Simoder-Base UI (TypeScript), the host `cssparser` crate is not
used. Base implements a CSS Syntax Level 3 style tokenizer (`game-assets/tokenizer.ts`) that
handles comments, quoted strings with escapes, unquoted `url(...)`, functions, identifiers,
at-keywords, hashes, numbers and punctuation with lenient recovery. `game-assets/css.ts` validates
through an allowlist: style rules plus allowlisted at-rules (`media`, `keyframes`,
`-webkit-keyframes`, `-moz-keyframes`, `font-face`, `page`, `supports`, `charset`; `@import`,
`@namespace` and unknown at-rules are dropped), and URLs restricted to safe virtual game asset
paths or base64 image data URIs. Every other URL becomes `about:blank`. Escaped `url(` and
`url(`/braces inside strings or comments are tokenized correctly rather than matched by substring.
Tests in `Simoder-Base/tests/game-assets.test.mjs` cover hostile comments, strings, escapes,
`@import`, `javascript:`, non-image `data:` URIs, traversal, external URLs and valid constructs.

### BND-09 — release-off `[dev_ui]` overlay pipeline

- The `[dev_ui]` direct-DOM developer overlay pipeline (discovery, SHA-256 trust, keybinds, MCP
  tool manifests/dispatch, overlay rects, clipboard polling, AppWindow overlay bootstrap) is now
  compiled only with the off-by-default Cargo feature `dev-ui-overlays` in `simoder-d3d9`. The
  default/release build links `win32_dev_ui_stub.rs`: no discovery, trust, registration or overlay
  policy is present; `dev_ui` mods are reported as absent and no overlay bootstrap is emitted.
- Generic host primitives used by developer surfaces remain in the production host:
  `SdSemanticHostApiV2::eval_ui_js` (EAWebKit eval), `SdToolApiV2::register_tool` /
  `HostToolRegistry` (tool registration), and `NativeTrustStore`/`NativeModUiRecord` admission.
- The approved on-demand EAWebKit inspector transport code remains, but it requires an approved
  `dev_ui` owner; with the feature off no owner can be approved, so the transport is unreachable.
- **Residual:** the overlay policy code still lives in `Simoder` behind the opt-in feature rather
  than in a DevTools/diagnostic mod. Moving discovery/trust/overlay/tool orchestration into a
  `Simoder-DevTools`/`Simoder-DevTools-Diagnostics` mod over the generic eval/tool/trust
  primitives requires a DevTools-side overlay lifecycle consumer (Diagnostics has no tick/overlay
  export yet) and a UI Inspector/Mods-UI trust handshake; tracked as follow-up.

## Consequences

- Shipped `d3d9.dll` carries no CSS/font/layout composition semantics and no default developer
  overlay pipeline; UI asset fixes and policy can ship in Simoder-Base without a native release.
- Base gains a small synchronous asset plan/request handshake and an AppWindow raw-asset endpoint;
  AppWindow shell no longer depends on a host-composed CSS link.
- Developer builds that need `[dev_ui]` overlays (for example UI Inspector) must enable
  `--features dev-ui-overlays`; release/default builds expose generic eval/tool/trust primitives
  only.

## Live verification (2026-12-24)

A live SimCity run with the candidate `d3d9.dll` and Base `ui/src/applicator` exposed two
integration defects that unit tests did not cover:

- The raw-asset UI bootstrap packet was **604,491 bytes**, above the historical 128 KiB EAWebKit
  bridge bound, so the Base renderer never mounted (`UI packet size out of bounds`). The x86 bound
  is now `MAX_UI_BOOTSTRAP_PACKET_BYTES = 4 MiB` (still a bounded safety ceiling) and the first
  oversized bootstrap is logged. A follow-up should split or cache the raw layout closure so the
  steady-state packet does not carry the full bootstrap.
- EAWebKit's ES5 JavaScript engine has no `Math.imul`; the Base FNV-1 hashes (Claim City locale
  references and layout filename hashes) threw `undefined is not a function`. Base now uses a
  16-bit-split FNV multiply and a regression test forbids `Math.imul(` in the composed bundle.

After the fixes the live run connected the declarative UI bridge, injected Base styles, rendered
the city HUD, applied Claim City raw templates (3 templates / 11 cities in the region), skipped
the intro, saved and returned to the menu with the Mods/Resume controls present. Evidence is kept
in the ignored live-test evidence record.
