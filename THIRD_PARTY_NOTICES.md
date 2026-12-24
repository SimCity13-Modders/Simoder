# Third-party components and provenance

Simoder's original code is licensed under the root MIT LICENSE, reproduced in the
distribution as `licenses/LICENSE.txt`. That license does not replace the licenses or
copyright notices of external components listed in this notice.

This notice covers the production x86 `d3d9.dll` built from the Cargo workspace with the
exact crate versions pinned in `Cargo.lock`. Crate names, versions, license expressions and
source locations are taken from Cargo metadata (the registry manifests and git dependency
pins) and the production dependency graph:

```text
cargo tree -p simoder-d3d9 --target i686-pc-windows-msvc --offline -e normal,build
```

Where a crate offers a choice of licenses, the elected license shown below is the one
Simoder relies on; the full upstream expression is preserved in the table. Copyright lines
are copied from the upstream license files where those files are present. Where a crate
publishes only a Cargo license expression, the upstream repository named here is the
authoritative notice source. The maintained engineering reference, regeneration procedure
and non-crate references are in [THIRD_PARTY.md](THIRD_PARTY.md).

## Bundled runtime crates

The production build links 244 third-party crates from crates.io and the pinned
OpenSCP git revision, plus the seven MIT-licensed `simoder-*` workspace crates:

| Crate | Version | License (Cargo expression) | Elected | Source |
| --- | --- | --- | --- | --- |
| adler2 | 2.0.1 | 0BSD OR MIT OR Apache-2.0 | MIT | https://crates.io/crates/adler2/2.0.1 |
| allocator-api2 | 0.2.21 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/allocator-api2/0.2.21 |
| anstyle | 1.0.15 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/anstyle/1.0.15 |
| anyhow | 1.0.105 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/anyhow/1.0.105 |
| arrayvec | 0.7.9 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/arrayvec/0.7.9 |
| base64 | 0.22.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/base64/0.22.1 |
| base64 | 0.23.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/base64/0.23.1 |
| base64-simd | 0.8.0 | MIT | MIT | https://crates.io/crates/base64-simd/0.8.0 |
| bitflags | 2.13.2 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/bitflags/2.13.2 |
| blake3 | 1.8.9 | CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception | Apache-2.0 | https://crates.io/crates/blake3/1.8.9 |
| block-buffer | 0.10.4 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/block-buffer/0.10.4 |
| bstr | 1.14.0 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/bstr/1.14.0 |
| bytecount | 0.6.9 | Apache-2.0/MIT | MIT | https://crates.io/crates/bytecount/0.6.9 |
| bytemuck | 1.25.2 | Zlib OR Apache-2.0 OR MIT | MIT | https://crates.io/crates/bytemuck/1.25.2 |
| byteorder | 1.5.1 | Unlicense OR MIT | MIT | https://crates.io/crates/byteorder/1.5.1 |
| byteorder-lite | 0.1.0 | Unlicense OR MIT | MIT | https://crates.io/crates/byteorder-lite/0.1.0 |
| bytes | 1.12.2 | MIT | MIT | https://crates.io/crates/bytes/1.12.2 |
| castaway | 0.2.4 | MIT | MIT | https://crates.io/crates/castaway/0.2.4 |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/cfg-if/1.0.5 |
| chrono | 0.4.45 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/chrono/0.4.45 |
| cobs | 0.3.0 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/cobs/0.3.0 |
| compact_str | 0.10.0 | MIT | MIT | https://crates.io/crates/compact_str/0.10.0 |
| constant_time_eq | 0.6.2 | CC0-1.0 OR MIT-0 OR Apache-2.0 | Apache-2.0 | https://crates.io/crates/constant_time_eq/0.6.2 |
| cookie | 0.18.3 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/cookie/0.18.3 |
| cow-utils | 0.1.3 | MIT | MIT | https://crates.io/crates/cow-utils/0.1.3 |
| cpufeatures | 0.2.17 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/cpufeatures/0.2.17 |
| cpufeatures | 0.3.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/cpufeatures/0.3.1 |
| crc32fast | 1.5.6 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/crc32fast/1.5.6 |
| crossbeam-channel | 0.5.17 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/crossbeam-channel/0.5.17 |
| crossbeam-utils | 0.8.23 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/crossbeam-utils/0.8.23 |
| crypto-common | 0.1.7 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/crypto-common/0.1.7 |
| darling | 0.24.1 | MIT | MIT | https://crates.io/crates/darling/0.24.1 |
| darling_core | 0.24.1 | MIT | MIT | https://crates.io/crates/darling_core/0.24.1 |
| darling_macro | 0.24.1 | MIT | MIT | https://crates.io/crates/darling_macro/0.24.1 |
| dbpf | 0.12.0 | MIT | MIT | https://github.com/Fluffy-SC2013/fluffy-open-scp (commit 0a5b3f8a31ec) |
| deranged | 0.5.9 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/deranged/0.5.9 |
| digest | 0.10.7 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/digest/0.10.7 |
| displaydoc | 0.2.7 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/displaydoc/0.2.7 |
| dpi | 0.1.2 | Apache-2.0 AND MIT | Apache-2.0, MIT | https://crates.io/crates/dpi/0.1.2 |
| dunce | 1.0.5 | CC0-1.0 OR MIT-0 OR Apache-2.0 | Apache-2.0 | https://crates.io/crates/dunce/1.0.5 |
| either | 1.19.0 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/either/1.19.0 |
| equivalent | 1.0.3 | Apache-2.0 OR MIT | MIT | https://crates.io/crates/equivalent/1.0.3 |
| erased-serde | 0.4.11 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/erased-serde/0.4.11 |
| escape-simd | 0.1.1 | MIT AND Apache-2.0 | MIT, Apache-2.0 | https://crates.io/crates/escape-simd/0.1.1 |
| fastrand | 2.5.0 | Apache-2.0 OR MIT | MIT | https://crates.io/crates/fastrand/2.5.0 |
| fdeflate | 0.3.7 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/fdeflate/0.3.7 |
| flate2 | 1.1.11 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/flate2/1.1.11 |
| foldhash | 0.1.5 | Zlib | Zlib | https://crates.io/crates/foldhash/0.1.5 |
| foldhash | 0.2.0 | Zlib | Zlib | https://crates.io/crates/foldhash/0.2.0 |
| form_urlencoded | 1.2.3 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/form_urlencoded/1.2.3 |
| generic-array | 0.14.7 | MIT | MIT | https://crates.io/crates/generic-array/0.14.7 |
| getrandom | 0.4.3 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/getrandom/0.4.3 |
| gltf | 1.4.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/gltf/1.4.1 |
| gltf-derive | 1.4.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/gltf-derive/1.4.1 |
| gltf-json | 1.4.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/gltf-json/1.4.1 |
| goblin | 0.9.3 | MIT | MIT | https://crates.io/crates/goblin/0.9.3 |
| hashbrown | 0.15.5 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/hashbrown/0.15.5 |
| hashbrown | 0.17.2 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/hashbrown/0.17.2 |
| heck | 0.5.0 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/heck/0.5.0 |
| hex | 0.4.3 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/hex/0.4.3 |
| hmac-sha1-compact | 1.1.9 | ISC | ISC | https://crates.io/crates/hmac-sha1-compact/1.1.9 |
| http | 1.6.0 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/http/1.6.0 |
| iced-x86 | 1.22.0 | MIT | MIT | https://crates.io/crates/iced-x86/1.22.0 |
| icu_collections | 2.4.0 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/icu_collections/2.4.0 |
| icu_locale_core | 2.4.0 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/icu_locale_core/2.4.0 |
| icu_locale_fallback | 2.4.0 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/icu_locale_fallback/2.4.0 |
| icu_locale_fallback_data | 2.4.0 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/icu_locale_fallback_data/2.4.0 |
| icu_normalizer | 2.4.0 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/icu_normalizer/2.4.0 |
| icu_normalizer_data | 2.4.0 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/icu_normalizer_data/2.4.0 |
| icu_properties | 2.4.0 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/icu_properties/2.4.0 |
| icu_properties_data | 2.4.0 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/icu_properties_data/2.4.0 |
| icu_provider | 2.4.0 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/icu_provider/2.4.0 |
| icu_segmenter | 2.4.0 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/icu_segmenter/2.4.0 |
| icu_segmenter_data | 2.4.0 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/icu_segmenter_data/2.4.0 |
| ident_case | 1.0.1 | MIT/Apache-2.0 | MIT | https://crates.io/crates/ident_case/1.0.1 |
| idna | 1.1.0 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/idna/1.1.0 |
| idna_adapter | 1.2.2 | Apache-2.0 OR MIT | MIT | https://crates.io/crates/idna_adapter/1.2.2 |
| image | 0.25.10 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/image/0.25.10 |
| indexmap | 2.14.2 | Apache-2.0 OR MIT | MIT | https://crates.io/crates/indexmap/2.14.2 |
| inflections | 1.1.1 | MIT | MIT | https://crates.io/crates/inflections/1.1.1 |
| itertools | 0.15.0 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/itertools/0.15.0 |
| itoa | 1.0.19 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/itoa/1.0.19 |
| json-escape-simd | 3.1.3 | MIT | MIT | https://crates.io/crates/json-escape-simd/3.1.3 |
| lazy_static | 1.5.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/lazy_static/1.5.1 |
| libc | 0.2.191 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/libc/0.2.191 |
| litemap | 0.8.3 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/litemap/0.8.3 |
| lock_api | 0.4.14 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/lock_api/0.4.14 |
| log | 0.4.35 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/log/0.4.35 |
| lru | 0.12.5 | MIT | MIT | https://crates.io/crates/lru/0.12.5 |
| maybe-dangling | 0.1.2 | Zlib OR MIT OR Apache-2.0 | MIT | https://crates.io/crates/maybe-dangling/0.1.2 |
| memchr | 2.8.3 | Unlicense OR MIT | MIT | https://crates.io/crates/memchr/2.8.3 |
| memmap2 | 0.9.12 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/memmap2/0.9.12 |
| miniz_oxide | 0.8.9 | MIT OR Zlib OR Apache-2.0 | MIT | https://crates.io/crates/miniz_oxide/0.8.9 |
| miniz_oxide | 0.9.1 | MIT OR Zlib OR Apache-2.0 | MIT | https://crates.io/crates/miniz_oxide/0.9.1 |
| mlua | 0.12.3 | MIT | MIT | https://crates.io/crates/mlua/0.12.3 |
| mlua-sys | 0.14.0 | MIT | MIT | https://crates.io/crates/mlua-sys/0.14.0 |
| moxcms | 0.8.1 | BSD-3-Clause OR Apache-2.0 | BSD-3-Clause | https://crates.io/crates/moxcms/0.8.1 |
| nonmax | 0.5.5 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/nonmax/0.5.5 |
| num-bigint | 0.4.8 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/num-bigint/0.4.8 |
| num-bigint | 0.5.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/num-bigint/0.5.1 |
| num-conv | 0.2.2 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/num-conv/0.2.2 |
| num-integer | 0.1.47 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/num-integer/0.1.47 |
| num-traits | 0.2.19 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/num-traits/0.2.19 |
| once_cell | 1.21.4 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/once_cell/1.21.4 |
| ordered-float | 2.10.1 | MIT | MIT | https://crates.io/crates/ordered-float/2.10.1 |
| outref | 0.5.2 | MIT | MIT | https://crates.io/crates/outref/0.5.2 |
| oxc | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc/0.158.0 |
| oxc-browserslist | 5.0.1 | MIT | MIT | https://crates.io/crates/oxc-browserslist/5.0.1 |
| oxc_allocator | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_allocator/0.158.0 |
| oxc_ast | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_ast/0.158.0 |
| oxc_ast_macros | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_ast_macros/0.158.0 |
| oxc_ast_visit | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_ast_visit/0.158.0 |
| oxc_codegen | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_codegen/0.158.0 |
| oxc_compat | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_compat/0.158.0 |
| oxc_data_structures | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_data_structures/0.158.0 |
| oxc_diagnostics | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_diagnostics/0.158.0 |
| oxc_ecmascript | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_ecmascript/0.158.0 |
| oxc_estree | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_estree/0.158.0 |
| oxc_index | 5.0.1 | MIT | MIT | https://crates.io/crates/oxc_index/5.0.1 |
| oxc_parser | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_parser/0.158.0 |
| oxc_regular_expression | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_regular_expression/0.158.0 |
| oxc_semantic | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_semantic/0.158.0 |
| oxc_sourcemap | 9.0.0 | BSD-3-Clause | BSD-3-Clause | https://crates.io/crates/oxc_sourcemap/9.0.0 |
| oxc_span | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_span/0.158.0 |
| oxc_str | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_str/0.158.0 |
| oxc_syntax | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_syntax/0.158.0 |
| oxc_transformer | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_transformer/0.158.0 |
| oxc_transformer_plugins | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_transformer_plugins/0.158.0 |
| oxc_traverse | 0.158.0 | MIT | MIT | https://crates.io/crates/oxc_traverse/0.158.0 |
| oxilangtag | 0.1.6 | MIT | MIT | https://crates.io/crates/oxilangtag/0.1.6 |
| parking_lot | 0.12.5 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/parking_lot/0.12.5 |
| parking_lot_core | 0.9.12 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/parking_lot_core/0.9.12 |
| percent-encoding | 2.3.2 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/percent-encoding/2.3.2 |
| phf | 0.14.0 | MIT | MIT | https://crates.io/crates/phf/0.14.0 |
| phf_generator | 0.14.0 | MIT | MIT | https://crates.io/crates/phf_generator/0.14.0 |
| phf_macros | 0.14.0 | MIT | MIT | https://crates.io/crates/phf_macros/0.14.0 |
| phf_shared | 0.14.0 | MIT | MIT | https://crates.io/crates/phf_shared/0.14.0 |
| plain | 0.2.3 | MIT/Apache-2.0 | MIT | https://crates.io/crates/plain/0.2.3 |
| png | 0.18.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/png/0.18.1 |
| postcard | 1.2.0 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/postcard/1.2.0 |
| potential_utf | 0.1.6 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/potential_utf/0.1.6 |
| powerfmt | 0.2.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/powerfmt/0.2.1 |
| proc-macro2 | 1.0.107 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/proc-macro2/1.0.107 |
| pxfm | 0.1.30 | BSD-3-Clause OR Apache-2.0 | BSD-3-Clause | https://crates.io/crates/pxfm/0.1.30 |
| quote | 1.0.47 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/quote/1.0.47 |
| raw-window-handle | 0.6.2 | MIT OR Apache-2.0 OR Zlib | MIT | https://crates.io/crates/raw-window-handle/0.6.2 |
| relative-path | 2.0.4 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/relative-path/2.0.4 |
| ropey | 1.6.1 | MIT | MIT | https://crates.io/crates/ropey/1.6.1 |
| rquickjs | 0.14.0 | MIT | MIT | https://crates.io/crates/rquickjs/0.14.0 |
| rquickjs-core | 0.14.0 | MIT | MIT | https://crates.io/crates/rquickjs-core/0.14.0 |
| rquickjs-sys | 0.14.0 | MIT | MIT | https://crates.io/crates/rquickjs-sys/0.14.0 |
| rustc-hash | 2.1.3 | Apache-2.0 OR MIT | MIT | https://crates.io/crates/rustc-hash/2.1.3 |
| rustversion | 1.0.23 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/rustversion/1.0.23 |
| rw4 | 0.12.0 | MIT | MIT | https://github.com/Fluffy-SC2013/fluffy-open-scp (commit 0a5b3f8a31ec) |
| same-file | 1.0.6 | Unlicense/MIT | MIT | https://crates.io/crates/same-file/1.0.6 |
| sc-format | 0.12.0 | MIT | MIT | https://crates.io/crates/sc-format/0.12.0 |
| sc-map | 0.12.0 | MIT | MIT | https://github.com/Fluffy-SC2013/fluffy-open-scp (commit 0a5b3f8a31ec) |
| sc-properties | 0.12.0 | MIT | MIT | https://github.com/Fluffy-SC2013/fluffy-open-scp (commit 0a5b3f8a31ec) |
| scopeguard | 1.2.0 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/scopeguard/1.2.0 |
| scroll | 0.12.0 | MIT | MIT | https://crates.io/crates/scroll/0.12.0 |
| scroll_derive | 0.12.1 | MIT | MIT | https://crates.io/crates/scroll_derive/0.12.1 |
| self_cell | 1.3.0 | Apache-2.0 OR GPL-2.0-only | Apache-2.0 | https://crates.io/crates/self_cell/1.3.0 |
| seq-macro | 0.3.6 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/seq-macro/0.3.6 |
| serde | 1.0.229 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/serde/1.0.229 |
| serde-value | 0.7.0 | MIT | MIT | https://crates.io/crates/serde-value/0.7.0 |
| serde_core | 1.0.229 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/serde_core/1.0.229 |
| serde_derive | 1.0.229 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/serde_derive/1.0.229 |
| serde_json | 1.0.154 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/serde_json/1.0.154 |
| serde_spanned | 0.6.9 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/serde_spanned/0.6.9 |
| serde_toon | 0.3.0 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/serde_toon/0.3.0 |
| serde_with | 3.25.0 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/serde_with/3.25.0 |
| serde_with_macros | 3.25.0 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/serde_with_macros/3.25.0 |
| sha2 | 0.10.9 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/sha2/0.10.9 |
| simd-adler32 | 0.3.10 | MIT | MIT | https://crates.io/crates/simd-adler32/0.3.10 |
| siphasher | 1.0.4 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/siphasher/1.0.4 |
| slotmap | 1.1.1 | Zlib | Zlib | https://crates.io/crates/slotmap/1.1.1 |
| smallvec | 1.16.6 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/smallvec/1.16.6 |
| smawk | 0.3.3 | MIT | MIT | https://crates.io/crates/smawk/0.3.3 |
| stable_deref_trait | 1.2.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/stable_deref_trait/1.2.1 |
| static_assertions | 1.1.0 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/static_assertions/1.1.0 |
| str_indices | 0.4.4 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/str_indices/0.4.4 |
| strsim | 0.11.1 | MIT | MIT | https://crates.io/crates/strsim/0.11.1 |
| strum | 0.27.2 | MIT | MIT | https://crates.io/crates/strum/0.27.2 |
| strum_macros | 0.27.2 | MIT | MIT | https://crates.io/crates/strum_macros/0.27.2 |
| syn | 2.0.119 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/syn/2.0.119 |
| syn | 3.0.10 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/syn/3.0.10 |
| synstructure | 0.14.0 | MIT | MIT | https://crates.io/crates/synstructure/0.14.0 |
| tao | 0.37.3 | Apache-2.0 | Apache-2.0 | https://crates.io/crates/tao/0.37.3 |
| tempfile | 3.27.0 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/tempfile/3.27.0 |
| textwrap | 0.16.4 | MIT | MIT | https://crates.io/crates/textwrap/0.16.4 |
| thiserror | 1.0.69 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/thiserror/1.0.69 |
| thiserror | 2.0.21 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/thiserror/2.0.21 |
| thiserror-impl | 1.0.69 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/thiserror-impl/1.0.69 |
| thiserror-impl | 2.0.21 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/thiserror-impl/2.0.21 |
| time | 0.3.55 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/time/0.3.55 |
| time-core | 0.1.9 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/time-core/0.1.9 |
| time-macros | 0.2.32 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/time-macros/0.2.32 |
| tinystr | 0.8.5 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/tinystr/0.8.5 |
| toml | 0.8.2 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/toml/0.8.2 |
| toml_datetime | 0.6.3 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/toml_datetime/0.6.3 |
| toml_edit | 0.20.2 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/toml_edit/0.20.2 |
| typeid | 1.0.3 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/typeid/1.0.3 |
| typenum | 1.20.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/typenum/1.20.1 |
| unicode-id-start | 1.5.0 | (MIT OR Apache-2.0) AND Unicode-3.0 | MIT, Unicode-3.0 | https://crates.io/crates/unicode-id-start/1.5.0 |
| unicode-ident | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 | MIT, Unicode-3.0 | https://crates.io/crates/unicode-ident/1.0.27 |
| unicode-segmentation | 1.13.3 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/unicode-segmentation/1.13.3 |
| unicode-width | 0.2.3 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/unicode-width/0.2.3 |
| url | 2.5.9 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/url/2.5.9 |
| utf8_iter | 1.1.0 | Apache-2.0 OR MIT | MIT | https://crates.io/crates/utf8_iter/1.1.0 |
| utf_types | 1.0.0 | Apache-2.0 OR MIT | MIT | https://crates.io/crates/utf_types/1.0.0 |
| vsimd | 0.8.0 | MIT | MIT | https://crates.io/crates/vsimd/0.8.0 |
| walkdir | 2.5.1 | Unlicense/MIT | MIT | https://crates.io/crates/walkdir/2.5.1 |
| webview2-com | 0.39.1 | MIT | MIT | https://crates.io/crates/webview2-com/0.39.1 |
| webview2-com-macros | 0.8.1 | MIT | MIT | https://crates.io/crates/webview2-com-macros/0.8.1 |
| webview2-com-sys | 0.39.1 | MIT | MIT | https://crates.io/crates/webview2-com-sys/0.39.1 |
| winapi-util | 0.1.11 | Unlicense OR MIT | MIT | https://crates.io/crates/winapi-util/0.1.11 |
| windows | 0.62.2 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/windows/0.62.2 |
| windows-collections | 0.3.2 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/windows-collections/0.3.2 |
| windows-core | 0.62.2 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/windows-core/0.62.2 |
| windows-future | 0.3.2 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/windows-future/0.3.2 |
| windows-implement | 0.60.2 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/windows-implement/0.60.2 |
| windows-interface | 0.59.3 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/windows-interface/0.59.3 |
| windows-link | 0.2.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/windows-link/0.2.1 |
| windows-numerics | 0.3.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/windows-numerics/0.3.1 |
| windows-result | 0.4.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/windows-result/0.4.1 |
| windows-strings | 0.5.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/windows-strings/0.5.1 |
| windows-sys | 0.61.2 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/windows-sys/0.61.2 |
| windows-threading | 0.2.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/windows-threading/0.2.1 |
| windows-version | 0.1.7 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/windows-version/0.1.7 |
| winnow | 0.5.40 | MIT | MIT | https://crates.io/crates/winnow/0.5.40 |
| writeable | 0.6.4 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/writeable/0.6.4 |
| wry | 0.57.4 | Apache-2.0 OR MIT | MIT | https://crates.io/crates/wry/0.57.4 |
| yoke | 0.8.4 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/yoke/0.8.4 |
| yoke-derive | 0.8.4 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/yoke-derive/0.8.4 |
| zerofrom | 0.1.8 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/zerofrom/0.1.8 |
| zerofrom-derive | 0.1.8 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/zerofrom-derive/0.1.8 |
| zerotrie | 0.2.5 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/zerotrie/0.2.5 |
| zerovec | 0.11.9 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/zerovec/0.11.9 |
| zerovec-derive | 0.11.7 | Unicode-3.0 | Unicode-3.0 | https://crates.io/crates/zerovec-derive/0.11.7 |
| zlib-rs | 0.6.9 | Zlib | Zlib | https://crates.io/crates/zlib-rs/0.6.9 |
| zmij | 1.0.23 | MIT | MIT | https://crates.io/crates/zmij/1.0.23 |
| zmij_ecma | 1.0.23 | MIT | MIT | https://crates.io/crates/zmij_ecma/1.0.23 |
| zune-core | 0.5.4 | MIT OR Apache-2.0 OR Zlib | MIT | https://crates.io/crates/zune-core/0.5.4 |
| zune-jpeg | 0.5.15 | MIT OR Apache-2.0 OR Zlib | MIT | https://crates.io/crates/zune-jpeg/0.5.15 |

## Build graph and vendored sources

The following crates participate in the build or supply vendored C sources; the exact
versions are pinned in `Cargo.lock`:

| Crate | Version | License (Cargo expression) | Elected | Source |
| --- | --- | --- | --- | --- |
| autocfg | 1.5.1 | Apache-2.0 OR MIT | MIT | https://crates.io/crates/autocfg/1.5.1 |
| bindgen | 0.72.1 | BSD-3-Clause | BSD-3-Clause | https://crates.io/crates/bindgen/0.72.1 |
| cc | 1.12.0 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/cc/1.12.0 |
| cexpr | 0.6.0 | Apache-2.0/MIT | MIT | https://crates.io/crates/cexpr/0.6.0 |
| clang-sys | 1.9.1 | Apache-2.0 | Apache-2.0 | https://crates.io/crates/clang-sys/1.9.1 |
| find-msvc-tools | 0.1.16 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/find-msvc-tools/0.1.16 |
| glob | 0.3.4 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/glob/0.3.4 |
| itertools | 0.13.0 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/itertools/0.13.0 |
| jobserver | 0.1.35 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/jobserver/0.1.35 |
| libloading | 0.8.9 | ISC | ISC | https://crates.io/crates/libloading/0.8.9 |
| lua-src | 551.1.1 | MIT | MIT | https://crates.io/crates/lua-src/551.1.1 |
| luajit-src | 210.7.5+63c8f1a | MIT | MIT | https://crates.io/crates/luajit-src/210.7.5+63c8f1a |
| luau0-src | 0.24.1+luau748 | MIT | MIT | https://crates.io/crates/luau0-src/0.24.1+luau748 |
| minimal-lexical | 0.2.1 | MIT/Apache-2.0 | MIT | https://crates.io/crates/minimal-lexical/0.2.1 |
| nom | 7.1.3 | MIT | MIT | https://crates.io/crates/nom/7.1.3 |
| pkg-config | 0.3.34 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/pkg-config/0.3.34 |
| prettyplease | 0.2.37 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/prettyplease/0.2.37 |
| regex | 1.13.2 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/regex/1.13.2 |
| regex-automata | 0.4.19 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/regex-automata/0.4.19 |
| regex-syntax | 0.8.12 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/regex-syntax/0.8.12 |
| shlex | 1.3.0 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/shlex/1.3.0 |
| shlex | 2.0.1 | MIT OR Apache-2.0 | MIT | https://crates.io/crates/shlex/2.0.1 |
| version_check | 0.9.5 | MIT/Apache-2.0 | MIT | https://crates.io/crates/version_check/0.9.5 |
| which | 8.0.6 | MIT | MIT | https://crates.io/crates/which/8.0.6 |

- **Luau 0.748** is compiled into the DLL from `luau0-src 0.24.1+luau748` (MIT). Copyright
  (c) 2022-2025 Aleksandr Orlenko (luau-src crate), (c) 2019-2024 Roblox Corporation and
  (c) 1994-2019 Lua.org, PUC-Rio. https://github.com/luau-lang/luau
- **QuickJS-NG** is bundled in `rquickjs-sys 0.14.0` (MIT) and compiled into the DLL through
  `rquickjs` / `rquickjs-core`. QuickJS copyright (c) 2017-2026 Fabrice Bellard, 2017-2024
  Charlie Gordon, 2023-2026 Ben Noordhuis and 2023-2026 Saul Ibarra Corretge.
  https://github.com/DelSkayn/rquickjs
- `lua-src` and `luajit-src` are alternative vendored engines present in the `mlua-sys` build
  graph; the `luau` feature selects `luau0-src` for this build.
- `bindgen`, `clang-sys`, `cc` and their dependencies run at build time only and are not
  redistributed as separate binaries.

## Copyright and attribution notices

- **adler2 2.0.1** — Authors: Jonas Schievink <jonasschievink@gmail.com>, oyvindln <oyvindln@users.noreply.github.com>
- **allocator-api2 0.2.21** — Authors: Zakarum <zaq.dev@icloud.com>
- **anstyle 1.0.15** — Copyright (c) Individual contributors
- **anyhow 1.0.105** — Authors: David Tolnay <dtolnay@gmail.com>
- **arrayvec 0.7.9** — Copyright (c) Ulrik Sverdrup "bluss" 2015-2023
- **autocfg 1.5.1** — Copyright (c) 2018 Josh Stone
- **base64 0.22.1** — Copyright (c) 2015 Alice Maz
- **base64 0.23.1** — Copyright (c) 2025 Alice Maz, Marshall Pierce
- **base64-simd 0.8.0** — license declared in Cargo metadata (MIT); copyright/notice retained at https://github.com/Nugine/simd
- **bindgen 0.72.1** — Copyright (c) 2013, Jyun-Yan You
- **bitflags 2.13.2** — Copyright (c) 2014 The Rust Project Developers
- **blake3 1.8.9** — Authors: Jack O'Connor <oconnor663@gmail.com>, Samuel Neves
- **block-buffer 0.10.4** — Copyright (c) 2018-2019 The RustCrypto Project Developers
- **bstr 1.14.0** — Copyright (c) 2018-2019 Andrew Gallant
- **bytecount 0.6.9** — Copyright (c) 2017 The bytecount Developers
- **bytemuck 1.25.2** — Copyright (c) 2019 Daniel "Lokathor" Gee.
- **byteorder 1.5.1** — Copyright (c) 2015 Andrew Gallant
- **byteorder-lite 0.1.0** — Copyright (c) 2015 Andrew Gallant
- **bytes 1.12.2** — Copyright (c) 2018 Carl Lerche
- **castaway 0.2.4** — Copyright (c) 2021 Stephen M. Coakley
- **cc 1.12.0** — Copyright (c) 2014 Alex Crichton
- **cexpr 0.6.0** — (C) Copyright 2016 Jethro G. Beekman
- **cfg-if 1.0.5** — Copyright (c) 2014 Alex Crichton
- **chrono 0.4.45** — Copyright (c) 2014, Kang Seonghoon.
- **clang-sys 1.9.1** — Authors: Kyle Mayes <kyle@mayeses.com>
- **cobs 0.3.0** — Copyright (c) 2015 The cobs.rs Developers
- **compact_str 0.10.0** — Copyright (c) 2021 Parker Timmerman
- **constant_time_eq 0.6.2** — Authors: Cesar Eduardo Barros <cesarb@cesarb.eti.br>
- **cookie 0.18.3** — Copyright (c) 2017 Sergio Benitez; Copyright (c) 2014 Alex Crichton
- **cow-utils 0.1.3** — Copyright (c) 2020 Ingvar Stepanyan
- **cpufeatures 0.2.17** — Copyright (c) 2020-2025 The RustCrypto Project Developers
- **cpufeatures 0.3.1** — Copyright (c) 2020-2026 The RustCrypto Project Developers
- **crc32fast 1.5.6** — Copyright (c) 2018 Sam Rijs, Alex Crichton and contributors
- **crossbeam-channel 0.5.17** — Copyright (c) 2019 The Crossbeam Project Developers
- **crossbeam-utils 0.8.23** — Copyright (c) 2019 The Crossbeam Project Developers
- **crypto-common 0.1.7** — Copyright (c) 2021 RustCrypto Developers
- **darling 0.24.1** — Copyright (c) 2017 Ted Driggs
- **darling_core 0.24.1** — Copyright (c) 2017 Ted Driggs
- **darling_macro 0.24.1** — Copyright (c) 2017 Ted Driggs
- **dbpf 0.12.0** — Copyright (c) 2026 Fluffy_CX
- **deranged 0.5.9** — Copyright (c) 2024 Jacob Pratt et al.
- **digest 0.10.7** — Copyright (c) 2017 Artyom Pavlov
- **displaydoc 0.2.7** — Authors: Jane Lusby <jlusby@yaah.dev>
- **dpi 0.1.2** — Copyright (c) 2018 Jorge Aparicio; copyright:; Copyright © 2005-2020 Rich Felker, et al.
- **dunce 1.0.5** — Authors: Kornel <kornel@geekhood.net>
- **either 1.19.0** — Copyright (c) 2015
- **equivalent 1.0.3** — Copyright (c) 2016--2023
- **erased-serde 0.4.11** — Authors: David Tolnay <dtolnay@gmail.com>
- **escape-simd 0.1.1** — Copyright (c) 2024-2026 LongYinan and contributors
- **fastrand 2.5.0** — Authors: Stjepan Glavina <stjepang@gmail.com>
- **fdeflate 0.3.7** — Authors: The image-rs Developers
- **find-msvc-tools 0.1.16** — Copyright (c) 2014 Alex Crichton
- **flate2 1.1.11** — Copyright (c) 2014-2026 Alex Crichton
- **foldhash 0.1.5** — Copyright (c) 2024 Orson Peters
- **foldhash 0.2.0** — Copyright (c) 2024 Orson Peters
- **form_urlencoded 1.2.3** — Copyright (c) 2013-2016 The rust-url developers
- **generic-array 0.14.7** — Copyright (c) 2015 Bartłomiej Kamiński
- **getrandom 0.4.3** — Copyright (c) 2018-2026 The rust-random Project Developers; Copyright (c) 2014 The Rust Project Developers
- **glob 0.3.4** — Copyright (c) 2014 The Rust Project Developers
- **gltf 1.4.1** — Copyright (c) 2017 The gltf Library Developers
- **gltf-derive 1.4.1** — Copyright (c) 2016 Vincent Prouillet
- **gltf-json 1.4.1** — Copyright (c) 2017 The gltf Library Developers
- **goblin 0.9.3** — Copyright (c) m4b 2016-2024
- **hashbrown 0.15.5** — Copyright (c) 2016 Amanieu d'Antras
- **hashbrown 0.17.2** — Copyright (c) 2016 Amanieu d'Antras
- **heck 0.5.0** — Copyright (c) 2015 The Rust Project Developers
- **hex 0.4.3** — Copyright (c) 2013-2014 The Rust Project Developers.; Copyright (c) 2015-2020 The rust-hex Developers
- **hmac-sha1-compact 1.1.9** — Copyright (c) 2021-2026, Frank Denis.
- **http 1.6.0** — Copyright (c) 2017 http-rs authors
- **iced-x86 1.22.0** — license declared in Cargo metadata (MIT); copyright/notice retained at https://github.com/icedland/iced
- **icu_collections 2.4.0** — Copyright © 2020-2024 Unicode, Inc.
- **icu_locale_core 2.4.0** — Copyright © 2020-2024 Unicode, Inc.
- **icu_locale_fallback 2.4.0** — Copyright © 2020-2024 Unicode, Inc.
- **icu_locale_fallback_data 2.4.0** — Copyright © 2020-2024 Unicode, Inc.
- **icu_normalizer 2.4.0** — Copyright © 2020-2024 Unicode, Inc.
- **icu_normalizer_data 2.4.0** — Copyright © 2020-2024 Unicode, Inc.
- **icu_properties 2.4.0** — Copyright © 2020-2024 Unicode, Inc.
- **icu_properties_data 2.4.0** — Copyright © 2020-2024 Unicode, Inc.
- **icu_provider 2.4.0** — Copyright © 2020-2024 Unicode, Inc.
- **icu_segmenter 2.4.0** — Copyright © 2020-2024 Unicode, Inc.
- **icu_segmenter_data 2.4.0** — Copyright © 2020-2024 Unicode, Inc.
- **ident_case 1.0.1** — Authors: Ted Driggs <ted.driggs@outlook.com>
- **idna 1.1.0** — Copyright (c) 2013-2025 The rust-url developers
- **idna_adapter 1.2.2** — Copyright (c) The rust-url developers
- **image 0.25.10** — Authors: The image-rs Developers
- **indexmap 2.14.2** — Copyright (c) 2016--2017
- **inflections 1.1.1** — Copyright (c) 2016 Caleb Meredith
- **itertools 0.13.0** — Copyright (c) 2015
- **itertools 0.15.0** — Copyright (c) 2015
- **itoa 1.0.19** — Authors: David Tolnay <dtolnay@gmail.com>
- **jobserver 0.1.35** — Copyright (c) 2014 Alex Crichton
- **json-escape-simd 3.1.3** — Copyright (c) 2024-2026 LongYinan and contributors
- **lazy_static 1.5.1** — Authors: Marvin Löbel <loebel.marvin@gmail.com>
- **libc 0.2.191** — Copyright (c) The Rust Project Developers
- **libloading 0.8.9** — Copyright © 2015, Simonas Kazlauskas
- **litemap 0.8.3** — Copyright © 2020-2024 Unicode, Inc.
- **lock_api 0.4.14** — Copyright (c) 2016 The Rust Project Developers
- **log 0.4.35** — Copyright (c) 2014 The Rust Project Developers
- **lru 0.12.5** — Copyright (c) 2016 Jerome Froelich
- **lua-src 551.1.1** — Copyright (c) 2020 Aleksandr Orlenko; Copyright © 1994–2017 Lua.org, PUC-Rio.
- **luajit-src 210.7.5+63c8f1a** — Copyright (c) 2020-2025 Aleksandr Orlenko
- **luau0-src 0.24.1+luau748** — Copyright (c) 2022-2025 Aleksandr Orlenko (luau-src crate); Copyright (c) 2019-2024 Roblox Corporation; Copyright (c) 1994–2019 Lua.org, PUC-Rio.
- **maybe-dangling 0.1.2** — Copyright (c) 2023 Daniel Henry-Mantilla <daniel.henry.mantilla@gmail.com>
- **memchr 2.8.3** — Copyright (c) 2015 Andrew Gallant
- **memmap2 0.9.12** — Copyright (c) 2020 Yevhenii Reizner; Copyright (c) 2015 Dan Burkert
- **minimal-lexical 0.2.1** — Authors: Alex Huszagh <ahuszagh@gmail.com>
- **miniz_oxide 0.8.9** — Copyright 2013-2014 RAD Game Tools and Valve Software; Copyright 2010-2014 Rich Geldreich and Tenacious Software LLC; Copyright (c) 2017 Frommi
- **miniz_oxide 0.9.1** — Copyright 2013-2014 RAD Game Tools and Valve Software; Copyright 2010-2014 Rich Geldreich and Tenacious Software LLC; Copyright (c) 2017 Frommi
- **mlua 0.12.3** — Copyright (c) 2019-2021 A. Orlenko; Copyright (c) 2017 rlua
- **mlua-sys 0.14.0** — Authors: Aleksandr Orlenko <zxteam@pm.me>
- **moxcms 0.8.1** — Copyright (c) Radzivon Bartoshyk. All rights reserved.
- **nom 7.1.3** — Copyright (c) 2014-2019 Geoffroy Couprie
- **nonmax 0.5.5** — Copyright (c) 2020 Lucien Greathouse
- **num-bigint 0.4.8** — Copyright (c) 2014 The Rust Project Developers
- **num-bigint 0.5.1** — Copyright (c) 2014 The Rust Project Developers
- **num-conv 0.2.2** — Copyright (c) Jacob Pratt
- **num-integer 0.1.47** — Copyright (c) 2014 The Rust Project Developers
- **num-traits 0.2.19** — Copyright (c) 2014 The Rust Project Developers
- **once_cell 1.21.4** — Authors: Aleksey Kladov <aleksey.kladov@gmail.com>
- **ordered-float 2.10.1** — Copyright (c) 2015 Jonathan Reem
- **outref 0.5.2** — Copyright (c) 2022 Nugine
- **oxc 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc-browserslist 5.0.1** — Authors: Boshen <boshenc@gmail.com>, Pig Fang <g-plane@hotmail.com>
- **oxc_allocator 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_ast 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_ast_macros 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_ast_visit 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_codegen 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_compat 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_data_structures 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_diagnostics 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_ecmascript 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_estree 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_index 5.0.1** — Authors: Boshen <boshenc@gmail.com>
- **oxc_parser 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_regular_expression 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_semantic 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_sourcemap 9.0.0** — Copyright (c) 2016 by Armin Ronacher.
- **oxc_span 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_str 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_syntax 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_transformer 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_transformer_plugins 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxc_traverse 0.158.0** — Authors: Boshen <boshenc@gmail.com>, Oxc contributors
- **oxilangtag 0.1.6** — Copyright (c) 2015-2021 Pyfisch Tpt
- **parking_lot 0.12.5** — Copyright (c) 2016 The Rust Project Developers
- **parking_lot_core 0.9.12** — Copyright (c) 2016 The Rust Project Developers
- **percent-encoding 2.3.2** — Copyright (c) 2013-2025 The rust-url developers
- **phf 0.14.0** — Copyright (c) 2014-2022 Steven Fackler, Yuki Okushi; COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
- **phf_generator 0.14.0** — Copyright (c) 2014-2022 Steven Fackler, Yuki Okushi; COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
- **phf_macros 0.14.0** — Copyright (c) 2014-2022 Steven Fackler, Yuki Okushi; COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
- **phf_shared 0.14.0** — Copyright (c) 2014-2022 Steven Fackler, Yuki Okushi; COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
- **pkg-config 0.3.34** — Copyright (c) 2014 Alex Crichton
- **plain 0.2.3** — Copyright (c) 2017 Plain contributors
- **png 0.18.1** — Copyright (c) 2015 nwin
- **postcard 1.2.0** — Copyright (c) 2019 Anthony James Munns
- **potential_utf 0.1.6** — Copyright © 2020-2024 Unicode, Inc.
- **powerfmt 0.2.1** — Copyright (c) 2023 Jacob Pratt et al.
- **prettyplease 0.2.37** — Authors: David Tolnay <dtolnay@gmail.com>
- **proc-macro2 1.0.107** — Authors: David Tolnay <dtolnay@gmail.com>, Alex Crichton <alex@alexcrichton.com>
- **pxfm 0.1.30** — Copyright (c) Radzivon Bartoshyk. All rights reserved.
- **quote 1.0.47** — Authors: David Tolnay <dtolnay@gmail.com>
- **raw-window-handle 0.6.2** — Copyright (c) 2019 Osspial
- **regex 1.13.2** — Copyright (c) 2014 The Rust Project Developers
- **regex-automata 0.4.19** — Copyright (c) 2014 The Rust Project Developers
- **regex-syntax 0.8.12** — Copyright (c) 2014 The Rust Project Developers
- **relative-path 2.0.4** — Copyright (c) 2014 The Rust Project Developers
- **ropey 1.6.1** — Copyright (c) 2017 Nathan Vegdahl
- **rquickjs 0.14.0** — Copyright (c) 2020 Mees Delzenne; Copyright (c) 2025 Rquickjs Contributors
- **rquickjs-core 0.14.0** — Authors: Mees Delzenne <mees.delzenne@gmail.com>, K. <kayo@illumium.org>
- **rquickjs-sys 0.14.0** — Authors: Mees Delzenne <mees.delzenne@gmail.com>
- **rustc-hash 2.1.3** — Authors: The Rust Project Developers
- **rustversion 1.0.23** — Authors: David Tolnay <dtolnay@gmail.com>
- **rw4 0.12.0** — Copyright (c) 2026 Fluffy_CX
- **same-file 1.0.6** — Copyright (c) 2017 Andrew Gallant
- **sc-format 0.12.0** — Copyright (c) 2026 Fluffy_CX
- **sc-map 0.12.0** — license declared in Cargo metadata (MIT); copyright/notice retained at https://github.com/Fluffy-SC2013/fluffy-open-scp (commit 0a5b3f8a31ec)
- **sc-properties 0.12.0** — Copyright (c) 2026 Fluffy_CX
- **scopeguard 1.2.0** — Copyright (c) 2016-2019 Ulrik Sverdrup "bluss" and scopeguard developers
- **scroll 0.12.0** — Copyright (c) m4b 2016
- **scroll_derive 0.12.1** — Copyright (c) 2017
- **self_cell 1.3.0** — Authors: Lukas Bergdoll <lukas.bergdoll@gmail.com>
- **seq-macro 0.3.6** — Authors: David Tolnay <dtolnay@gmail.com>
- **serde 1.0.229** — Authors: Erick Tryzelaar <erick.tryzelaar@gmail.com>, David Tolnay <dtolnay@gmail.com>
- **serde-value 0.7.0** — Copyright (c) 2016 arcnmx
- **serde_core 1.0.229** — Authors: Erick Tryzelaar <erick.tryzelaar@gmail.com>, David Tolnay <dtolnay@gmail.com>
- **serde_derive 1.0.229** — Authors: Erick Tryzelaar <erick.tryzelaar@gmail.com>, David Tolnay <dtolnay@gmail.com>
- **serde_json 1.0.154** — license declared in Cargo metadata (MIT OR Apache-2.0); copyright/notice retained at https://github.com/serde-rs/json
- **serde_spanned 0.6.9** — Copyright (c) Individual contributors
- **serde_toon 0.3.0** — Copyright (c) 2025 Hxphsts
- **serde_with 3.25.0** — Copyright (c) 2015
- **serde_with_macros 3.25.0** — Copyright (c) 2015
- **sha2 0.10.9** — Copyright (c) 2006-2009 Graydon Hoare; Copyright (c) 2009-2013 Mozilla Foundation; Copyright (c) 2016 Artyom Pavlov
- **shlex 1.3.0** — Copyright (c) 2015 Nicholas Allegra (comex).
- **shlex 2.0.1** — Copyright (c) 2015 Nicholas Allegra (comex).
- **simd-adler32 0.3.10** — Copyright (c) [2021] [Marvin Countryman]
- **siphasher 1.0.4** — Authors: Frank Denis <github@pureftpd.org>
- **slotmap 1.1.1** — Copyright (c) 2021 Orson Peters <orsonpeters@gmail.com>
- **smallvec 1.16.6** — Copyright (c) 2018 The Servo Project Developers
- **smawk 0.3.3** — Copyright (c) 2017 Martin Geisler
- **stable_deref_trait 1.2.1** — Copyright (c) 2017 Robert Grosse
- **static_assertions 1.1.0** — Copyright (c) 2017 Nikolai Vazquez
- **str_indices 0.4.4** — Authors: Nathan Vegdahl <cessen@cessen.com>
- **strsim 0.11.1** — Copyright (c) 2015 Danny Guo; Copyright (c) 2016 Titus Wormer <tituswormer@gmail.com>; Copyright (c) 2018 Akash Kurdekar
- **strum 0.27.2** — Copyright (c) 2019 Peter Glotfelty
- **strum_macros 0.27.2** — Copyright (c) 2019 Peter Glotfelty
- **syn 2.0.119** — Authors: David Tolnay <dtolnay@gmail.com>
- **syn 3.0.10** — Authors: David Tolnay <dtolnay@gmail.com>
- **synstructure 0.14.0** — Copyright 2016 Nika Layzell
- **tao 0.37.3** — Authors: Tauri Programme within The Commons Conservancy, The winit contributors
- **tempfile 3.27.0** — Copyright (c) 2015 Steven Allen
- **textwrap 0.16.4** — Copyright (c) 2016 Martin Geisler
- **thiserror 1.0.69** — Authors: David Tolnay <dtolnay@gmail.com>
- **thiserror 2.0.21** — Authors: David Tolnay <dtolnay@gmail.com>
- **thiserror-impl 1.0.69** — Authors: David Tolnay <dtolnay@gmail.com>
- **thiserror-impl 2.0.21** — Authors: David Tolnay <dtolnay@gmail.com>
- **time 0.3.55** — Copyright (c) Jacob Pratt et al.
- **time-core 0.1.9** — Copyright (c) Jacob Pratt et al.
- **time-macros 0.2.32** — Copyright (c) Jacob Pratt et al.
- **tinystr 0.8.5** — Copyright © 2020-2024 Unicode, Inc.
- **toml 0.8.2** — Copyright (c) Individual contributors
- **toml_datetime 0.6.3** — Copyright (c) 2014 Alex Crichton
- **toml_edit 0.20.2** — Copyright (c) Individual contributors
- **typeid 1.0.3** — Authors: David Tolnay <dtolnay@gmail.com>
- **typenum 1.20.1** — Copyright (c) 2014 Paho Lurie-Gregg
- **unicode-id-start 1.5.0** — Copyright © 1991-2023 Unicode, Inc.
- **unicode-ident 1.0.27** — Copyright © 1991-2023 Unicode, Inc.
- **unicode-segmentation 1.13.3** — Copyright (c) 2015 The Rust Project Developers
- **unicode-width 0.2.3** — Copyright (c) 2015 The Rust Project Developers
- **url 2.5.9** — Copyright (c) 2013-2025 The rust-url developers
- **utf8_iter 1.1.0** — Copyright Mozilla Foundation
- **utf_types 1.0.0** — Copyright Mozilla Foundation
- **version_check 0.9.5** — Copyright (c) 2017-2018 Sergio Benitez; COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
- **vsimd 0.8.0** — license declared in Cargo metadata (MIT); copyright/notice retained at https://github.com/Nugine/simd
- **walkdir 2.5.1** — Copyright (c) 2015 Andrew Gallant
- **webview2-com 0.39.1** — license declared in Cargo metadata (MIT); copyright/notice retained at https://github.com/wravery/webview2-rs
- **webview2-com-macros 0.8.1** — license declared in Cargo metadata (MIT); copyright/notice retained at https://github.com/wravery/webview2-rs
- **webview2-com-sys 0.39.1** — license declared in Cargo metadata (MIT); copyright/notice retained at https://github.com/wravery/webview2-rs
- **which 8.0.6** — Copyright (c) 2015 fangyuanziti
- **winapi-util 0.1.11** — Copyright (c) 2017 Andrew Gallant
- **windows 0.62.2** — Copyright (c) Microsoft Corporation.
- **windows-collections 0.3.2** — Copyright (c) Microsoft Corporation.
- **windows-core 0.62.2** — Copyright (c) Microsoft Corporation.
- **windows-future 0.3.2** — Copyright (c) Microsoft Corporation.
- **windows-implement 0.60.2** — Copyright (c) Microsoft Corporation.
- **windows-interface 0.59.3** — Copyright (c) Microsoft Corporation.
- **windows-link 0.2.1** — Copyright (c) Microsoft Corporation.
- **windows-numerics 0.3.1** — Copyright (c) Microsoft Corporation.
- **windows-result 0.4.1** — Copyright (c) Microsoft Corporation.
- **windows-strings 0.5.1** — Copyright (c) Microsoft Corporation.
- **windows-sys 0.61.2** — Copyright (c) Microsoft Corporation.
- **windows-threading 0.2.1** — Copyright (c) Microsoft Corporation.
- **windows-version 0.1.7** — Copyright (c) Microsoft Corporation.
- **winnow 0.5.40** — license declared in Cargo metadata (MIT); copyright/notice retained at https://github.com/winnow-rs/winnow
- **writeable 0.6.4** — Copyright © 2020-2024 Unicode, Inc.
- **wry 0.57.4** — Copyright (c) 2020-2023 Ngo Iok Ui & Tauri Programme within The Commons Conservancy
- **yoke 0.8.4** — Copyright © 2020-2024 Unicode, Inc.
- **yoke-derive 0.8.4** — Copyright © 2020-2024 Unicode, Inc.
- **zerofrom 0.1.8** — Copyright © 2020-2024 Unicode, Inc.
- **zerofrom-derive 0.1.8** — Copyright © 2020-2024 Unicode, Inc.
- **zerotrie 0.2.5** — Copyright © 2020-2024 Unicode, Inc.
- **zerovec 0.11.9** — Copyright © 2020-2024 Unicode, Inc.
- **zerovec-derive 0.11.7** — Copyright © 2020-2024 Unicode, Inc.
- **zlib-rs 0.6.9** — (C) 2024 Trifecta Tech Foundation
- **zmij 1.0.23** — Authors: David Tolnay <dtolnay@gmail.com>
- **zmij_ecma 1.0.23** — Authors: David Tolnay <dtolnay@gmail.com>, magic-akari <akari.ccino@gmail.com>
- **zune-core 0.5.4** — Copyright (c) zune-image developers
- **zune-jpeg 0.5.15** — Copyright (c) zune-image developers

## Full license texts

The following standard texts cover the elected licenses above. Per-crate copyright notices
are listed in the previous section.

### MIT License

```text
MIT License

Copyright (c) the respective authors and contributors.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### Apache License 2.0

```text
                              Apache License
                        Version 2.0, January 2004
                     http://www.apache.org/licenses/

TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION

1. Definitions.

   "License" shall mean the terms and conditions for use, reproduction,
   and distribution as defined by Sections 1 through 9 of this document.

   "Licensor" shall mean the copyright owner or entity authorized by
   the copyright owner that is granting the License.

   "Legal Entity" shall mean the union of the acting entity and all
   other entities that control, are controlled by, or are under common
   control with that entity. For the purposes of this definition,
   "control" means (i) the power, direct or indirect, to cause the
   direction or management of such entity, whether by contract or
   otherwise, or (ii) ownership of fifty percent (50%) or more of the
   outstanding shares, or (iii) beneficial ownership of such entity.

   "You" (or "Your") shall mean an individual or Legal Entity
   exercising permissions granted by this License.

   "Source" form shall mean the preferred form for making modifications,
   including but not limited to software source code, documentation
   source, and configuration files.

   "Object" form shall mean any form resulting from mechanical
   transformation or translation of a Source form, including but
   not limited to compiled object code, generated documentation,
   and conversions to other media types.

   "Work" shall mean the work of authorship, whether in Source or
   Object form, made available under the License, as indicated by a
   copyright notice that is included in or attached to the work
   (an example is provided in the Appendix below).

   "Derivative Works" shall mean any work, whether in Source or Object
   form, that is based on (or derived from) the Work and for which the
   editorial revisions, annotations, elaborations, or other modifications
   represent, as a whole, an original work of authorship. For the purposes
   of this License, Derivative Works shall not include works that remain
   separable from, or merely link (or bind by name) to the interfaces of,
   the Work and Derivative Works thereof.

   "Contribution" shall mean any work of authorship, including
   the original version of the Work and any modifications or additions
   to that Work or Derivative Works thereof, that is intentionally
   submitted to Licensor for inclusion in the Work by the copyright owner
   or by an individual or Legal Entity authorized to submit on behalf of
   the copyright owner. For the purposes of this definition, "submitted"
   means any form of electronic, verbal, or written communication sent
   to the Licensor or its representatives, including but not limited to
   communication on electronic mailing lists, source code control systems,
   and issue tracking systems that are managed by, or on behalf of, the
   Licensor for the purpose of discussing and improving the Work, but
   excluding communication that is conspicuously marked or otherwise
   designated in writing by the copyright owner as "Not a Contribution."

   "Contributor" shall mean Licensor and any individual or Legal Entity
   on behalf of whom a Contribution has been received by Licensor and
   subsequently incorporated within the Work.

2. Grant of Copyright License. Subject to the terms and conditions of
   this License, each Contributor hereby grants to You a perpetual,
   worldwide, non-exclusive, no-charge, royalty-free, irrevocable
   copyright license to reproduce, prepare Derivative Works of,
   publicly display, publicly perform, sublicense, and distribute the
   Work and such Derivative Works in Source or Object form.

3. Grant of Patent License. Subject to the terms and conditions of
   this License, each Contributor hereby grants to You a perpetual,
   worldwide, non-exclusive, no-charge, royalty-free, irrevocable
   (except as stated in this section) patent license to make, have made,
   use, offer to sell, sell, import, and otherwise transfer the Work,
   where such license applies only to those patent claims licensable
   by such Contributor that are necessarily infringed by their
   Contribution(s) alone or by combination of their Contribution(s)
   with the Work to which such Contribution(s) was submitted. If You
   institute patent litigation against any entity (including a
   cross-claim or counterclaim in a lawsuit) alleging that the Work
   or a Contribution incorporated within the Work constitutes direct
   or contributory patent infringement, then any patent licenses
   granted to You under this License for that Work shall terminate
   as of the date such litigation is filed.

4. Redistribution. You may reproduce and distribute copies of the
   Work or Derivative Works thereof in any medium, with or without
   modifications, and in Source or Object form, provided that You
   meet the following conditions:

   (a) You must give any other recipients of the Work or
       Derivative Works a copy of this License; and

   (b) You must cause any modified files to carry prominent notices
       stating that You changed the files; and

   (c) You must retain, in the Source form of any Derivative Works
       that You distribute, all copyright, patent, trademark, and
       attribution notices from the Source form of the Work,
       excluding those notices that do not pertain to any part of
       the Derivative Works; and

   (d) If the Work includes a "NOTICE" text file as part of its
       distribution, then any Derivative Works that You distribute must
       include a readable copy of the attribution notices contained
       within such NOTICE file, excluding those notices that do not
       pertain to any part of the Derivative Works, in at least one
       of the following places: within a NOTICE text file distributed
       as part of the Derivative Works; within the Source form or
       documentation, if provided along with the Derivative Works; or,
       within a display generated by the Derivative Works, if and
       wherever such third-party notices normally appear. The contents
       of the NOTICE file are for informational purposes only and
       do not modify the License. You may add Your own attribution
       notices within Derivative Works that You distribute, alongside
       or as an addendum to the NOTICE text from the Work, provided
       that such additional attribution notices cannot be construed
       as modifying the License.

   You may add Your own copyright statement to Your modifications and
   may provide additional or different license terms and conditions
   for use, reproduction, or distribution of Your modifications, or
   for any such Derivative Works as a whole, provided Your use,
   reproduction, and distribution of the Work otherwise complies with
   the conditions stated in this License.

5. Submission of Contributions. Unless You explicitly state otherwise,
   any Contribution intentionally submitted for inclusion in the Work
   by You to the Licensor shall be under the terms and conditions of
   this License, without any additional terms or conditions.
   Notwithstanding the above, nothing herein shall supersede or modify
   the terms of any separate license agreement you may have executed
   with Licensor regarding such Contributions.

6. Trademarks. This License does not grant permission to use the trade
   names, trademarks, service marks, or product names of the Licensor,
   except as required for reasonable and customary use in describing the
   origin of the Work and reproducing the content of the NOTICE file.

7. Disclaimer of Warranty. Unless required by applicable law or
   agreed to in writing, Licensor provides the Work (and each
   Contributor provides its Contributions) on an "AS IS" BASIS,
   WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or
   implied, including, without limitation, any warranties or conditions
   of TITLE, NON-INFRINGEMENT, MERCHANTABILITY, or FITNESS FOR A
   PARTICULAR PURPOSE. You are solely responsible for determining the
   appropriateness of using or redistributing the Work and assume any
   risks associated with Your exercise of permissions under this License.

8. Limitation of Liability. In no event and under no legal theory,
   whether in tort (including negligence), contract, or otherwise,
   unless required by applicable law (such as deliberate and grossly
   negligent acts) or agreed to in writing, shall any Contributor be
   liable to You for damages, including any direct, indirect, special,
   incidental, or consequential damages of any character arising as a
   result of this License or out of the use or inability to use the
   Work (including but not limited to damages for loss of goodwill,
   work stoppage, computer failure or malfunction, or any and all
   other commercial damages or losses), even if such Contributor
   has been advised of the possibility of such damages.

9. Accepting Warranty or Additional Liability. While redistributing
   the Work or Derivative Works thereof, You may choose to offer,
   and charge a fee for, acceptance of support, warranty, indemnity,
   or other liability obligations and/or rights consistent with this
   License. However, in accepting such obligations, You may act only
   on Your own behalf and on Your sole responsibility, not on behalf
   of any other Contributor, and only if You agree to indemnify,
   defend, and hold each Contributor harmless for any liability
   incurred by, or claims asserted against, such Contributor by reason
   of your accepting any such warranty or additional liability.

END OF TERMS AND CONDITIONS
```

### BSD 3-Clause License

```text
BSD 3-Clause License

Copyright (c) the respective authors and contributors.
All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

* Redistributions of source code must retain the above copyright notice, this
  list of conditions and the following disclaimer.

* Redistributions in binary form must reproduce the above copyright notice,
  this list of conditions and the following disclaimer in the documentation
  and/or other materials provided with the distribution.

* Neither the name of the copyright holder nor the names of its
  contributors may be used to endorse or promote products derived from
  this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### ISC License

```text
Copyright (c) the respective authors and contributors.

Permission to use, copy, modify, and/or distribute this software for any purpose with or without
fee is hereby granted, provided that the above copyright notice and this permission notice appear
in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES WITH REGARD TO THIS
SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE
AUTHOR BE LIABLE FOR ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN ACTION OF CONTRACT,
NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF
THIS SOFTWARE.
```

### Zlib License

```text
Copyright (c) the respective authors and contributors.

This software is provided 'as-is', without any express or implied warranty. In
no event will the authors be held liable for any damages arising from the use of
this software.

Permission is granted to anyone to use this software for any purpose, including
commercial applications, and to alter it and redistribute it freely, subject to
the following restrictions:

 1. The origin of this software must not be misrepresented; you must not claim
    that you wrote the original software. If you use this software in a product,
    an acknowledgment in the product documentation would be appreciated but is
    not required.

 2. Altered source versions must be plainly marked as such, and must not be
    misrepresented as being the original software.

 3. This notice may not be removed or altered from any source distribution.
```

### Unicode License V3

```text
UNICODE LICENSE V3

COPYRIGHT AND PERMISSION NOTICE

Copyright © 2020-2024 Unicode, Inc.

NOTICE TO USER: Carefully read the following legal agreement. BY
DOWNLOADING, INSTALLING, COPYING OR OTHERWISE USING DATA FILES, AND/OR
SOFTWARE, YOU UNEQUIVOCALLY ACCEPT, AND AGREE TO BE BOUND BY, ALL OF THE
TERMS AND CONDITIONS OF THIS AGREEMENT. IF YOU DO NOT AGREE, DO NOT
DOWNLOAD, INSTALL, COPY, DISTRIBUTE OR USE THE DATA FILES OR SOFTWARE.

Permission is hereby granted, free of charge, to any person obtaining a
copy of data files and any associated documentation (the "Data Files") or
software and any associated documentation (the "Software") to deal in the
Data Files or Software without restriction, including without limitation
the rights to use, copy, modify, merge, publish, distribute, and/or sell
copies of the Data Files or Software, and to permit persons to whom the
Data Files or Software are furnished to do so, provided that either (a)
this copyright and permission notice appear with all copies of the Data
Files or Software, or (b) this copyright and permission notice appear in
associated Documentation.

THE DATA FILES AND SOFTWARE ARE PROVIDED "AS IS", WITHOUT WARRANTY OF ANY
KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT OF
THIRD PARTY RIGHTS.

IN NO EVENT SHALL THE COPYRIGHT HOLDER OR HOLDERS INCLUDED IN THIS NOTICE
BE LIABLE FOR ANY CLAIM, OR ANY SPECIAL INDIRECT OR CONSEQUENTIAL DAMAGES,
OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS,
WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION,
ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THE DATA
FILES OR SOFTWARE.

Except as contained in this notice, the name of a copyright holder shall
not be used in advertising or otherwise to promote the sale, use or other
dealings in these Data Files or Software without prior written
authorization of the copyright holder.

SPDX-License-Identifier: Unicode-3.0

—

Portions of ICU4X may have been adapted from ICU4C and/or ICU4J.
ICU 1.8.1 to ICU 57.1 © 1995-2016 International Business Machines Corporation and others.
```

# EA game data and external catalogs

EA game binaries, package files, and game assets are excluded from the repository and are
not covered by Simoder's MIT license. No EA state, region-property or unit-template bytes are
committed, distributed or cached by the repository. The region synthesizer reads all
EA-derived inputs at runtime from the user's own installed game data and keeps them only in
process memory:

- Caspiar/Confluence unit templates, the shipped-shape city unit-table base records and the
  city/region zones stock tails from `SimCityData/SimCityDataEP1.package` (`08068AED` states);
  and
- the neutral region-group properties from
  `SimCityData/SimCity_RegionTerrain0.package` (`00B1B104:0xC2A9C48F:*`).

The tests use locally installed game data when present, otherwise a synthetic authored
fixture; the EA-parity digest assertions are gated on real data. No `state_donor.bin`,
`region_props_donor.bin`, `region_units.bin` or equivalent EA asset is tracked. The derived
region cache stores only a receipt manifest (`manifest.json`) without a DBPF package and
lists generated state entries as overlay receipts, not cached EA bytes.

Regional transport and resource XML/JSON data derived from authored declarations remain
Simoder's own project data. EA game data is never redistributed. OpenSC5 and OpenSCP are
independently implemented importers for external catalogs and JSON exports; their source
trees and catalogs are not bundled as tracked project sources. Imported names, descriptions,
comments and other data retain their source's terms; provenance hashes do not grant
redistribution rights. Users must check those terms before sharing imported data.
