# Third-party references and dependencies

Simoder's original code is licensed under the MIT [LICENSE](LICENSE).
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) is the legal notice shipped with the
production x86 `d3d9.dll`; this document is the maintained engineering reference for
provenance, dependency scope and regeneration.

## Dependency scope and provenance

- **Build system:** Cargo only. The production artifact is the one integrated x86 `d3d9.dll`
  built with `cargo build --release --target i686-pc-windows-msvc -p simoder-d3d9 --offline`.
  There is no other build system or tracked native library bundle in this repository.
- **Source of truth:** `Cargo.lock` pins the exact versions. License expressions, source
  links and crate identity are taken from Cargo metadata; the production graph is
  `cargo tree -p simoder-d3d9 --target i686-pc-windows-msvc --offline -e normal,build`.
- **Scope at Alpha 0.4:** the production graph contains 268 third-party crates — 244 linked
  runtime crates and 24 build-graph crates — plus the seven workspace crates (`simoder-core`,
  `simoder-formats`, `simoder-mods`, `simoder-scripting`, `simoder-typescript`, `simoder-crash`,
  `simoder-d3d9`), all MIT. The full inventory is below and is mirrored in the shipped notice.
- **License election:** where a crate offers a choice (`MIT OR Apache-2.0`, `Unlicense OR MIT`,
  `CC0-1.0 OR Apache-2.0`, etc.), Simoder relies on the elected license in the notice and
  reproduces the full upstream expression. Where a crate publishes only a Cargo license
  expression and no license file, the notice names the upstream repository as the notice
  source rather than guessing a copyright holder.

## Principal components

| Component | Version(s) | Use | License | Source |
| --- | --- | --- | --- | --- |
| Simoder-OpenSCP (`dbpf`, `sc-properties`, `rw4`, `sc-map`, `sc-format`) | 0.12.0 (git pin `0a5b3f8a31ec`) | DBPF, PROP, RW4 and map codecs | MIT | https://github.com/Fluffy-SC2013/fluffy-open-scp |
| Luau via `mlua` / `mlua-sys` / `luau0-src` | vm + 0.748 | Embedded Luau VM and compiler | MIT | https://github.com/luau-lang/luau |
| QuickJS-NG via `rquickjs` / `rquickjs-core` / `rquickjs-sys` | 0.14.0 | Embedded ECMAScript engine | MIT | https://github.com/DelSkayn/rquickjs |
| Oxc / `oxc_sourcemap` | 0.158.0 / 9.0.0 | TypeScript/JavaScript parsing, transformation and codegen | MIT / BSD-3-Clause | https://github.com/oxc-project/oxc |
| `windows-sys`, `windows` and `windows-*` | 0.61.2 / 0.62.2 | Win32 and COM bindings | MIT OR Apache-2.0 (MIT elected) | https://github.com/microsoft/windows-rs |
| `tao`, `wry`, `webview2-com` | 0.37.3 / 0.57.4 / 0.39.1 | App-window host and WebView2 integration | Apache-2.0 / Apache-2.0 OR MIT / MIT | https://github.com/tauri-apps/tao, https://github.com/tauri-apps/wry, https://github.com/wravery/webview2-rs |
| `iced-x86`, `goblin` | 1.22.0 / 0.9.3 | x86 decoding and PE parsing | MIT | https://github.com/icedland/iced, https://github.com/m4b/goblin |
| `png`, `image`, `gltf`, `flate2`, `zlib-rs` | current Cargo.lock | Image/GLTF codecs and compression | MIT/Apache-2.0 or Zlib | crates.io (see inventory) |
| `serde`, `serde_json`, `serde_toon`, `serde_with`, `toml`, `toml_edit` | current Cargo.lock | Serialization and strict persisted-document parsing | MIT OR Apache-2.0 | crates.io (see inventory) |
| `sha2`, `blake3`, `base64`, `hex` | current Cargo.lock | Hashing and encoding | MIT/Apache-2.0 / Apache-2.0 | crates.io (see inventory) |

The diagnostic capture codecs now live in the separate `Simoder-DevTools-Diagnostics` mod:
`texpresso` (DXT decoding) is no longer in the host dependency graph, while `png` remains in the
host for MCP game-frame capture and mod-raster handling and is covered above.

## Build-time code generation and vendored sources

- **Luau 0.748** is compiled into the DLL from the vendored `luau0-src` package (selected by
  the `mlua` `luau` feature). Its MIT notice is reproduced in the shipped notice.
- **QuickJS-NG** C sources are bundled inside `rquickjs-sys` and compiled into the DLL by its
  build script; the QuickJS MIT notice is reproduced in the shipped notice.
- **Bindgen / clang-sys / cc** run at build time for x86 bindings and C compilation; their
  license and copyright entries are listed in the inventory and notice. They are not separate
  redistributed binaries.
- **Windows WebView2:** the `webview2-com` crate supplies the loader bindings; the WebView2
  Runtime itself is an OS/system component and is not bundled by Simoder.
- **TOON:** persisted-document parsing uses the `serde_toon` crate together with project
  strictness/persistence code; no custom third-party parser is vendored. TOML manifests use
  the Rust `toml` crate.

## External references and non-bundled material

- **OpenSC5:** research reference [TornadoCookie/OpenSC5](https://github.com/TornadoCookie/OpenSC5),
  inspected at commit `0100e3ab15eb7a09fdaa29c8f4616fa86191145f` (MIT). Relevant reference
  files: [`package.c`](https://github.com/TornadoCookie/OpenSC5/blob/0100e3ab15eb7a09fdaa29c8f4616fa86191145f/src/filetypes/package.c)
  and [`prop.c`](https://github.com/TornadoCookie/OpenSC5/blob/0100e3ab15eb7a09fdaa29c8f4616fa86191145f/src/filetypes/prop.c).
  Simoder independently validates structures against local game files; it does not adopt
  OpenSC5 source or its unchecked decompressor/lossy parsed-value model.
- **OpenSCP:** `sc-format` 0.12.0 comes from crates.io and the `dbpf`/`sc-properties`/`rw4`/`sc-map`
  crates are consumed as one pinned Cargo git dependency at commit
  `0a5b3f8a31ec41c0fe7c1cb16f140da6d348af02` (MIT, Copyright (c) 2026 Fluffy_CX).
  The pin is temporary until OpenSCP publishes the map/transport crate on crates.io. No
  OpenSCP engine sources are copied into this repository.
- **SimCityPak:** the [SimCityPak discussion](https://community.simtropolis.com/forums/topic/53278-simcitypak-modding-tool/)
  is historical context only; claims from old SimCityPak implementations are not accepted
  without validation against the current executable and resources.
- **External tooling:** MCP servers, DevTools CLIs, authoring compilers and example mods belong
  to their own repositories (`Simoder-DevTools`, `Simoder-DevTools-MCP`/`Simoder-MCP`,
  `Simoder-DevTools-Authoring`, `Simoder-Mod-Examples`) and are not part of the runtime
  distribution. TypeScript/JS handling uses the embedded Oxc and rquickjs crates; no Node.js
  runtime or external TypeScript compiler is bundled.

## Full production dependency inventory

Generated from `Cargo.lock`, Cargo metadata and the production dependency graph. `Runtime`
crates are linked into the release DLL; `build` crates participate in the build graph or
supply vendored C sources.

| Crate | Version | License (Cargo expression) | Elected | Scope | Source |
| --- | --- | --- | --- | --- | --- |
| adler2 | 2.0.1 | 0BSD OR MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/adler2/2.0.1 |
| allocator-api2 | 0.2.21 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/allocator-api2/0.2.21 |
| anstyle | 1.0.15 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/anstyle/1.0.15 |
| anyhow | 1.0.105 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/anyhow/1.0.105 |
| arrayvec | 0.7.9 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/arrayvec/0.7.9 |
| autocfg | 1.5.1 | Apache-2.0 OR MIT | MIT | build | https://crates.io/crates/autocfg/1.5.1 |
| base64 | 0.22.1 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/base64/0.22.1 |
| base64 | 0.23.1 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/base64/0.23.1 |
| base64-simd | 0.8.0 | MIT | MIT | runtime | https://crates.io/crates/base64-simd/0.8.0 |
| bindgen | 0.72.1 | BSD-3-Clause | BSD-3-Clause | build | https://crates.io/crates/bindgen/0.72.1 |
| bitflags | 2.13.2 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/bitflags/2.13.2 |
| blake3 | 1.8.9 | CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception | Apache-2.0 | runtime | https://crates.io/crates/blake3/1.8.9 |
| block-buffer | 0.10.4 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/block-buffer/0.10.4 |
| bstr | 1.14.0 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/bstr/1.14.0 |
| bytecount | 0.6.9 | Apache-2.0/MIT | MIT | runtime | https://crates.io/crates/bytecount/0.6.9 |
| bytemuck | 1.25.2 | Zlib OR Apache-2.0 OR MIT | MIT | runtime | https://crates.io/crates/bytemuck/1.25.2 |
| byteorder | 1.5.1 | Unlicense OR MIT | MIT | runtime | https://crates.io/crates/byteorder/1.5.1 |
| byteorder-lite | 0.1.0 | Unlicense OR MIT | MIT | runtime | https://crates.io/crates/byteorder-lite/0.1.0 |
| bytes | 1.12.2 | MIT | MIT | runtime | https://crates.io/crates/bytes/1.12.2 |
| castaway | 0.2.4 | MIT | MIT | runtime | https://crates.io/crates/castaway/0.2.4 |
| cc | 1.12.0 | MIT OR Apache-2.0 | MIT | build | https://crates.io/crates/cc/1.12.0 |
| cexpr | 0.6.0 | Apache-2.0/MIT | MIT | build | https://crates.io/crates/cexpr/0.6.0 |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/cfg-if/1.0.5 |
| chrono | 0.4.45 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/chrono/0.4.45 |
| clang-sys | 1.9.1 | Apache-2.0 | Apache-2.0 | build | https://crates.io/crates/clang-sys/1.9.1 |
| cobs | 0.3.0 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/cobs/0.3.0 |
| compact_str | 0.10.0 | MIT | MIT | runtime | https://crates.io/crates/compact_str/0.10.0 |
| constant_time_eq | 0.6.2 | CC0-1.0 OR MIT-0 OR Apache-2.0 | Apache-2.0 | runtime | https://crates.io/crates/constant_time_eq/0.6.2 |
| cookie | 0.18.3 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/cookie/0.18.3 |
| cow-utils | 0.1.3 | MIT | MIT | runtime | https://crates.io/crates/cow-utils/0.1.3 |
| cpufeatures | 0.2.17 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/cpufeatures/0.2.17 |
| cpufeatures | 0.3.1 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/cpufeatures/0.3.1 |
| crc32fast | 1.5.6 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/crc32fast/1.5.6 |
| crossbeam-channel | 0.5.17 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/crossbeam-channel/0.5.17 |
| crossbeam-utils | 0.8.23 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/crossbeam-utils/0.8.23 |
| crypto-common | 0.1.7 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/crypto-common/0.1.7 |
| darling | 0.24.1 | MIT | MIT | runtime | https://crates.io/crates/darling/0.24.1 |
| darling_core | 0.24.1 | MIT | MIT | runtime | https://crates.io/crates/darling_core/0.24.1 |
| darling_macro | 0.24.1 | MIT | MIT | runtime | https://crates.io/crates/darling_macro/0.24.1 |
| dbpf | 0.12.0 | MIT | MIT | runtime | https://github.com/Fluffy-SC2013/fluffy-open-scp (commit 0a5b3f8a31ec) |
| deranged | 0.5.9 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/deranged/0.5.9 |
| digest | 0.10.7 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/digest/0.10.7 |
| displaydoc | 0.2.7 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/displaydoc/0.2.7 |
| dpi | 0.1.2 | Apache-2.0 AND MIT | Apache-2.0, MIT | runtime | https://crates.io/crates/dpi/0.1.2 |
| dunce | 1.0.5 | CC0-1.0 OR MIT-0 OR Apache-2.0 | Apache-2.0 | runtime | https://crates.io/crates/dunce/1.0.5 |
| either | 1.19.0 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/either/1.19.0 |
| equivalent | 1.0.3 | Apache-2.0 OR MIT | MIT | runtime | https://crates.io/crates/equivalent/1.0.3 |
| erased-serde | 0.4.11 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/erased-serde/0.4.11 |
| escape-simd | 0.1.1 | MIT AND Apache-2.0 | MIT, Apache-2.0 | runtime | https://crates.io/crates/escape-simd/0.1.1 |
| fastrand | 2.5.0 | Apache-2.0 OR MIT | MIT | runtime | https://crates.io/crates/fastrand/2.5.0 |
| fdeflate | 0.3.7 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/fdeflate/0.3.7 |
| find-msvc-tools | 0.1.16 | MIT OR Apache-2.0 | MIT | build | https://crates.io/crates/find-msvc-tools/0.1.16 |
| flate2 | 1.1.11 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/flate2/1.1.11 |
| foldhash | 0.1.5 | Zlib | Zlib | runtime | https://crates.io/crates/foldhash/0.1.5 |
| foldhash | 0.2.0 | Zlib | Zlib | runtime | https://crates.io/crates/foldhash/0.2.0 |
| form_urlencoded | 1.2.3 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/form_urlencoded/1.2.3 |
| generic-array | 0.14.7 | MIT | MIT | runtime | https://crates.io/crates/generic-array/0.14.7 |
| getrandom | 0.4.3 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/getrandom/0.4.3 |
| glob | 0.3.4 | MIT OR Apache-2.0 | MIT | build | https://crates.io/crates/glob/0.3.4 |
| gltf | 1.4.1 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/gltf/1.4.1 |
| gltf-derive | 1.4.1 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/gltf-derive/1.4.1 |
| gltf-json | 1.4.1 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/gltf-json/1.4.1 |
| goblin | 0.9.3 | MIT | MIT | runtime | https://crates.io/crates/goblin/0.9.3 |
| hashbrown | 0.15.5 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/hashbrown/0.15.5 |
| hashbrown | 0.17.2 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/hashbrown/0.17.2 |
| heck | 0.5.0 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/heck/0.5.0 |
| hex | 0.4.3 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/hex/0.4.3 |
| hmac-sha1-compact | 1.1.9 | ISC | ISC | runtime | https://crates.io/crates/hmac-sha1-compact/1.1.9 |
| http | 1.6.0 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/http/1.6.0 |
| iced-x86 | 1.22.0 | MIT | MIT | runtime | https://crates.io/crates/iced-x86/1.22.0 |
| icu_collections | 2.4.0 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/icu_collections/2.4.0 |
| icu_locale_core | 2.4.0 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/icu_locale_core/2.4.0 |
| icu_locale_fallback | 2.4.0 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/icu_locale_fallback/2.4.0 |
| icu_locale_fallback_data | 2.4.0 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/icu_locale_fallback_data/2.4.0 |
| icu_normalizer | 2.4.0 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/icu_normalizer/2.4.0 |
| icu_normalizer_data | 2.4.0 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/icu_normalizer_data/2.4.0 |
| icu_properties | 2.4.0 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/icu_properties/2.4.0 |
| icu_properties_data | 2.4.0 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/icu_properties_data/2.4.0 |
| icu_provider | 2.4.0 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/icu_provider/2.4.0 |
| icu_segmenter | 2.4.0 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/icu_segmenter/2.4.0 |
| icu_segmenter_data | 2.4.0 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/icu_segmenter_data/2.4.0 |
| ident_case | 1.0.1 | MIT/Apache-2.0 | MIT | runtime | https://crates.io/crates/ident_case/1.0.1 |
| idna | 1.1.0 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/idna/1.1.0 |
| idna_adapter | 1.2.2 | Apache-2.0 OR MIT | MIT | runtime | https://crates.io/crates/idna_adapter/1.2.2 |
| image | 0.25.10 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/image/0.25.10 |
| indexmap | 2.14.2 | Apache-2.0 OR MIT | MIT | runtime | https://crates.io/crates/indexmap/2.14.2 |
| inflections | 1.1.1 | MIT | MIT | runtime | https://crates.io/crates/inflections/1.1.1 |
| itertools | 0.13.0 | MIT OR Apache-2.0 | MIT | build | https://crates.io/crates/itertools/0.13.0 |
| itertools | 0.15.0 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/itertools/0.15.0 |
| itoa | 1.0.19 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/itoa/1.0.19 |
| jobserver | 0.1.35 | MIT OR Apache-2.0 | MIT | build | https://crates.io/crates/jobserver/0.1.35 |
| json-escape-simd | 3.1.3 | MIT | MIT | runtime | https://crates.io/crates/json-escape-simd/3.1.3 |
| lazy_static | 1.5.1 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/lazy_static/1.5.1 |
| libc | 0.2.191 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/libc/0.2.191 |
| libloading | 0.8.9 | ISC | ISC | build | https://crates.io/crates/libloading/0.8.9 |
| litemap | 0.8.3 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/litemap/0.8.3 |
| lock_api | 0.4.14 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/lock_api/0.4.14 |
| log | 0.4.35 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/log/0.4.35 |
| lru | 0.12.5 | MIT | MIT | runtime | https://crates.io/crates/lru/0.12.5 |
| lua-src | 551.1.1 | MIT | MIT | build | https://crates.io/crates/lua-src/551.1.1 |
| luajit-src | 210.7.5+63c8f1a | MIT | MIT | build | https://crates.io/crates/luajit-src/210.7.5+63c8f1a |
| luau0-src | 0.24.1+luau748 | MIT | MIT | build | https://crates.io/crates/luau0-src/0.24.1+luau748 |
| maybe-dangling | 0.1.2 | Zlib OR MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/maybe-dangling/0.1.2 |
| memchr | 2.8.3 | Unlicense OR MIT | MIT | runtime | https://crates.io/crates/memchr/2.8.3 |
| memmap2 | 0.9.12 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/memmap2/0.9.12 |
| minimal-lexical | 0.2.1 | MIT/Apache-2.0 | MIT | build | https://crates.io/crates/minimal-lexical/0.2.1 |
| miniz_oxide | 0.8.9 | MIT OR Zlib OR Apache-2.0 | MIT | runtime | https://crates.io/crates/miniz_oxide/0.8.9 |
| miniz_oxide | 0.9.1 | MIT OR Zlib OR Apache-2.0 | MIT | runtime | https://crates.io/crates/miniz_oxide/0.9.1 |
| mlua | 0.12.3 | MIT | MIT | runtime | https://crates.io/crates/mlua/0.12.3 |
| mlua-sys | 0.14.0 | MIT | MIT | runtime | https://crates.io/crates/mlua-sys/0.14.0 |
| moxcms | 0.8.1 | BSD-3-Clause OR Apache-2.0 | BSD-3-Clause | runtime | https://crates.io/crates/moxcms/0.8.1 |
| nom | 7.1.3 | MIT | MIT | build | https://crates.io/crates/nom/7.1.3 |
| nonmax | 0.5.5 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/nonmax/0.5.5 |
| num-bigint | 0.4.8 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/num-bigint/0.4.8 |
| num-bigint | 0.5.1 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/num-bigint/0.5.1 |
| num-conv | 0.2.2 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/num-conv/0.2.2 |
| num-integer | 0.1.47 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/num-integer/0.1.47 |
| num-traits | 0.2.19 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/num-traits/0.2.19 |
| once_cell | 1.21.4 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/once_cell/1.21.4 |
| ordered-float | 2.10.1 | MIT | MIT | runtime | https://crates.io/crates/ordered-float/2.10.1 |
| outref | 0.5.2 | MIT | MIT | runtime | https://crates.io/crates/outref/0.5.2 |
| oxc | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc/0.158.0 |
| oxc-browserslist | 5.0.1 | MIT | MIT | runtime | https://crates.io/crates/oxc-browserslist/5.0.1 |
| oxc_allocator | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_allocator/0.158.0 |
| oxc_ast | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_ast/0.158.0 |
| oxc_ast_macros | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_ast_macros/0.158.0 |
| oxc_ast_visit | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_ast_visit/0.158.0 |
| oxc_codegen | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_codegen/0.158.0 |
| oxc_compat | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_compat/0.158.0 |
| oxc_data_structures | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_data_structures/0.158.0 |
| oxc_diagnostics | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_diagnostics/0.158.0 |
| oxc_ecmascript | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_ecmascript/0.158.0 |
| oxc_estree | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_estree/0.158.0 |
| oxc_index | 5.0.1 | MIT | MIT | runtime | https://crates.io/crates/oxc_index/5.0.1 |
| oxc_parser | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_parser/0.158.0 |
| oxc_regular_expression | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_regular_expression/0.158.0 |
| oxc_semantic | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_semantic/0.158.0 |
| oxc_sourcemap | 9.0.0 | BSD-3-Clause | BSD-3-Clause | runtime | https://crates.io/crates/oxc_sourcemap/9.0.0 |
| oxc_span | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_span/0.158.0 |
| oxc_str | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_str/0.158.0 |
| oxc_syntax | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_syntax/0.158.0 |
| oxc_transformer | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_transformer/0.158.0 |
| oxc_transformer_plugins | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_transformer_plugins/0.158.0 |
| oxc_traverse | 0.158.0 | MIT | MIT | runtime | https://crates.io/crates/oxc_traverse/0.158.0 |
| oxilangtag | 0.1.6 | MIT | MIT | runtime | https://crates.io/crates/oxilangtag/0.1.6 |
| parking_lot | 0.12.5 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/parking_lot/0.12.5 |
| parking_lot_core | 0.9.12 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/parking_lot_core/0.9.12 |
| percent-encoding | 2.3.2 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/percent-encoding/2.3.2 |
| phf | 0.14.0 | MIT | MIT | runtime | https://crates.io/crates/phf/0.14.0 |
| phf_generator | 0.14.0 | MIT | MIT | runtime | https://crates.io/crates/phf_generator/0.14.0 |
| phf_macros | 0.14.0 | MIT | MIT | runtime | https://crates.io/crates/phf_macros/0.14.0 |
| phf_shared | 0.14.0 | MIT | MIT | runtime | https://crates.io/crates/phf_shared/0.14.0 |
| pkg-config | 0.3.34 | MIT OR Apache-2.0 | MIT | build | https://crates.io/crates/pkg-config/0.3.34 |
| plain | 0.2.3 | MIT/Apache-2.0 | MIT | runtime | https://crates.io/crates/plain/0.2.3 |
| png | 0.18.1 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/png/0.18.1 |
| postcard | 1.2.0 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/postcard/1.2.0 |
| potential_utf | 0.1.6 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/potential_utf/0.1.6 |
| powerfmt | 0.2.1 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/powerfmt/0.2.1 |
| prettyplease | 0.2.37 | MIT OR Apache-2.0 | MIT | build | https://crates.io/crates/prettyplease/0.2.37 |
| proc-macro2 | 1.0.107 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/proc-macro2/1.0.107 |
| pxfm | 0.1.30 | BSD-3-Clause OR Apache-2.0 | BSD-3-Clause | runtime | https://crates.io/crates/pxfm/0.1.30 |
| quote | 1.0.47 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/quote/1.0.47 |
| raw-window-handle | 0.6.2 | MIT OR Apache-2.0 OR Zlib | MIT | runtime | https://crates.io/crates/raw-window-handle/0.6.2 |
| regex | 1.13.2 | MIT OR Apache-2.0 | MIT | build | https://crates.io/crates/regex/1.13.2 |
| regex-automata | 0.4.19 | MIT OR Apache-2.0 | MIT | build | https://crates.io/crates/regex-automata/0.4.19 |
| regex-syntax | 0.8.12 | MIT OR Apache-2.0 | MIT | build | https://crates.io/crates/regex-syntax/0.8.12 |
| relative-path | 2.0.4 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/relative-path/2.0.4 |
| ropey | 1.6.1 | MIT | MIT | runtime | https://crates.io/crates/ropey/1.6.1 |
| rquickjs | 0.14.0 | MIT | MIT | runtime | https://crates.io/crates/rquickjs/0.14.0 |
| rquickjs-core | 0.14.0 | MIT | MIT | runtime | https://crates.io/crates/rquickjs-core/0.14.0 |
| rquickjs-sys | 0.14.0 | MIT | MIT | runtime | https://crates.io/crates/rquickjs-sys/0.14.0 |
| rustc-hash | 2.1.3 | Apache-2.0 OR MIT | MIT | runtime | https://crates.io/crates/rustc-hash/2.1.3 |
| rustversion | 1.0.23 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/rustversion/1.0.23 |
| rw4 | 0.12.0 | MIT | MIT | runtime | https://github.com/Fluffy-SC2013/fluffy-open-scp (commit 0a5b3f8a31ec) |
| same-file | 1.0.6 | Unlicense/MIT | MIT | runtime | https://crates.io/crates/same-file/1.0.6 |
| sc-format | 0.12.0 | MIT | MIT | runtime | https://crates.io/crates/sc-format/0.12.0 |
| sc-map | 0.12.0 | MIT | MIT | runtime | https://github.com/Fluffy-SC2013/fluffy-open-scp (commit 0a5b3f8a31ec) |
| sc-properties | 0.12.0 | MIT | MIT | runtime | https://github.com/Fluffy-SC2013/fluffy-open-scp (commit 0a5b3f8a31ec) |
| scopeguard | 1.2.0 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/scopeguard/1.2.0 |
| scroll | 0.12.0 | MIT | MIT | runtime | https://crates.io/crates/scroll/0.12.0 |
| scroll_derive | 0.12.1 | MIT | MIT | runtime | https://crates.io/crates/scroll_derive/0.12.1 |
| self_cell | 1.3.0 | Apache-2.0 OR GPL-2.0-only | Apache-2.0 | runtime | https://crates.io/crates/self_cell/1.3.0 |
| seq-macro | 0.3.6 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/seq-macro/0.3.6 |
| serde | 1.0.229 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/serde/1.0.229 |
| serde-value | 0.7.0 | MIT | MIT | runtime | https://crates.io/crates/serde-value/0.7.0 |
| serde_core | 1.0.229 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/serde_core/1.0.229 |
| serde_derive | 1.0.229 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/serde_derive/1.0.229 |
| serde_json | 1.0.154 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/serde_json/1.0.154 |
| serde_spanned | 0.6.9 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/serde_spanned/0.6.9 |
| serde_toon | 0.3.0 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/serde_toon/0.3.0 |
| serde_with | 3.25.0 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/serde_with/3.25.0 |
| serde_with_macros | 3.25.0 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/serde_with_macros/3.25.0 |
| sha2 | 0.10.9 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/sha2/0.10.9 |
| shlex | 1.3.0 | MIT OR Apache-2.0 | MIT | build | https://crates.io/crates/shlex/1.3.0 |
| shlex | 2.0.1 | MIT OR Apache-2.0 | MIT | build | https://crates.io/crates/shlex/2.0.1 |
| simd-adler32 | 0.3.10 | MIT | MIT | runtime | https://crates.io/crates/simd-adler32/0.3.10 |
| siphasher | 1.0.4 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/siphasher/1.0.4 |
| slotmap | 1.1.1 | Zlib | Zlib | runtime | https://crates.io/crates/slotmap/1.1.1 |
| smallvec | 1.16.6 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/smallvec/1.16.6 |
| smawk | 0.3.3 | MIT | MIT | runtime | https://crates.io/crates/smawk/0.3.3 |
| stable_deref_trait | 1.2.1 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/stable_deref_trait/1.2.1 |
| static_assertions | 1.1.0 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/static_assertions/1.1.0 |
| str_indices | 0.4.4 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/str_indices/0.4.4 |
| strsim | 0.11.1 | MIT | MIT | runtime | https://crates.io/crates/strsim/0.11.1 |
| strum | 0.27.2 | MIT | MIT | runtime | https://crates.io/crates/strum/0.27.2 |
| strum_macros | 0.27.2 | MIT | MIT | runtime | https://crates.io/crates/strum_macros/0.27.2 |
| syn | 2.0.119 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/syn/2.0.119 |
| syn | 3.0.10 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/syn/3.0.10 |
| synstructure | 0.14.0 | MIT | MIT | runtime | https://crates.io/crates/synstructure/0.14.0 |
| tao | 0.37.3 | Apache-2.0 | Apache-2.0 | runtime | https://crates.io/crates/tao/0.37.3 |
| tempfile | 3.27.0 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/tempfile/3.27.0 |
| textwrap | 0.16.4 | MIT | MIT | runtime | https://crates.io/crates/textwrap/0.16.4 |
| thiserror | 1.0.69 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/thiserror/1.0.69 |
| thiserror | 2.0.21 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/thiserror/2.0.21 |
| thiserror-impl | 1.0.69 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/thiserror-impl/1.0.69 |
| thiserror-impl | 2.0.21 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/thiserror-impl/2.0.21 |
| time | 0.3.55 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/time/0.3.55 |
| time-core | 0.1.9 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/time-core/0.1.9 |
| time-macros | 0.2.32 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/time-macros/0.2.32 |
| tinystr | 0.8.5 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/tinystr/0.8.5 |
| toml | 0.8.2 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/toml/0.8.2 |
| toml_datetime | 0.6.3 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/toml_datetime/0.6.3 |
| toml_edit | 0.20.2 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/toml_edit/0.20.2 |
| typeid | 1.0.3 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/typeid/1.0.3 |
| typenum | 1.20.1 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/typenum/1.20.1 |
| unicode-id-start | 1.5.0 | (MIT OR Apache-2.0) AND Unicode-3.0 | MIT, Unicode-3.0 | runtime | https://crates.io/crates/unicode-id-start/1.5.0 |
| unicode-ident | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 | MIT, Unicode-3.0 | runtime | https://crates.io/crates/unicode-ident/1.0.27 |
| unicode-segmentation | 1.13.3 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/unicode-segmentation/1.13.3 |
| unicode-width | 0.2.3 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/unicode-width/0.2.3 |
| url | 2.5.9 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/url/2.5.9 |
| utf8_iter | 1.1.0 | Apache-2.0 OR MIT | MIT | runtime | https://crates.io/crates/utf8_iter/1.1.0 |
| utf_types | 1.0.0 | Apache-2.0 OR MIT | MIT | runtime | https://crates.io/crates/utf_types/1.0.0 |
| version_check | 0.9.5 | MIT/Apache-2.0 | MIT | build | https://crates.io/crates/version_check/0.9.5 |
| vsimd | 0.8.0 | MIT | MIT | runtime | https://crates.io/crates/vsimd/0.8.0 |
| walkdir | 2.5.1 | Unlicense/MIT | MIT | runtime | https://crates.io/crates/walkdir/2.5.1 |
| webview2-com | 0.39.1 | MIT | MIT | runtime | https://crates.io/crates/webview2-com/0.39.1 |
| webview2-com-macros | 0.8.1 | MIT | MIT | runtime | https://crates.io/crates/webview2-com-macros/0.8.1 |
| webview2-com-sys | 0.39.1 | MIT | MIT | runtime | https://crates.io/crates/webview2-com-sys/0.39.1 |
| which | 8.0.6 | MIT | MIT | build | https://crates.io/crates/which/8.0.6 |
| winapi-util | 0.1.11 | Unlicense OR MIT | MIT | runtime | https://crates.io/crates/winapi-util/0.1.11 |
| windows | 0.62.2 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/windows/0.62.2 |
| windows-collections | 0.3.2 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/windows-collections/0.3.2 |
| windows-core | 0.62.2 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/windows-core/0.62.2 |
| windows-future | 0.3.2 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/windows-future/0.3.2 |
| windows-implement | 0.60.2 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/windows-implement/0.60.2 |
| windows-interface | 0.59.3 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/windows-interface/0.59.3 |
| windows-link | 0.2.1 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/windows-link/0.2.1 |
| windows-numerics | 0.3.1 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/windows-numerics/0.3.1 |
| windows-result | 0.4.1 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/windows-result/0.4.1 |
| windows-strings | 0.5.1 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/windows-strings/0.5.1 |
| windows-sys | 0.61.2 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/windows-sys/0.61.2 |
| windows-threading | 0.2.1 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/windows-threading/0.2.1 |
| windows-version | 0.1.7 | MIT OR Apache-2.0 | MIT | runtime | https://crates.io/crates/windows-version/0.1.7 |
| winnow | 0.5.40 | MIT | MIT | runtime | https://crates.io/crates/winnow/0.5.40 |
| writeable | 0.6.4 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/writeable/0.6.4 |
| wry | 0.57.4 | Apache-2.0 OR MIT | MIT | runtime | https://crates.io/crates/wry/0.57.4 |
| yoke | 0.8.4 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/yoke/0.8.4 |
| yoke-derive | 0.8.4 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/yoke-derive/0.8.4 |
| zerofrom | 0.1.8 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/zerofrom/0.1.8 |
| zerofrom-derive | 0.1.8 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/zerofrom-derive/0.1.8 |
| zerotrie | 0.2.5 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/zerotrie/0.2.5 |
| zerovec | 0.11.9 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/zerovec/0.11.9 |
| zerovec-derive | 0.11.7 | Unicode-3.0 | Unicode-3.0 | runtime | https://crates.io/crates/zerovec-derive/0.11.7 |
| zlib-rs | 0.6.9 | Zlib | Zlib | runtime | https://crates.io/crates/zlib-rs/0.6.9 |
| zmij | 1.0.23 | MIT | MIT | runtime | https://crates.io/crates/zmij/1.0.23 |
| zmij_ecma | 1.0.23 | MIT | MIT | runtime | https://crates.io/crates/zmij_ecma/1.0.23 |
| zune-core | 0.5.4 | MIT OR Apache-2.0 OR Zlib | MIT | runtime | https://crates.io/crates/zune-core/0.5.4 |
| zune-jpeg | 0.5.15 | MIT OR Apache-2.0 OR Zlib | MIT | runtime | https://crates.io/crates/zune-jpeg/0.5.15 |

## Regeneration

After a dependency change, run from the repository root:

```powershell
cargo metadata --format-version 1 --offline
cargo tree -p simoder-d3d9 --target i686-pc-windows-msvc --offline -e normal,build --prefix none --format "{p}|{l}"
```

Update `Cargo.lock`-pinned versions, license expressions, elected licenses, source links and
copyright notices in both this file and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
Do not add a component to the notice unless it is in the actual production or build graph.
