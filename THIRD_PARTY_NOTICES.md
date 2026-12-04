# Third-party components and provenance

Simoder's original code is licensed under the root MIT LICENSE. That license
does not replace the licenses or copyright notices of external components.

| Component | Use | License / source |
| --- | --- | --- |
| MinHook v1.3.4, including Hacker Disassembler Engine | Downloaded by CMake and linked into the loader | BSD-2-Clause; retain the complete upstream LICENSE.txt, including HDE notices. https://github.com/TsudaKageyu/minhook |
| Dear ImGui v1.92.9 and Win32/DX9 backends | Downloaded by CMake and linked into the overlay | MIT, copyright Omar Cornut. https://github.com/ocornut/imgui |
| Luau 0.695 (`1f6ff5d6f0072f2fab2adf35d1ffbaae7d848ad0`) | VM and compiler statically linked into Core for source-generation and verified Base compilation | MIT; full `LICENSE.txt` installed as `licenses/luau-LICENSE.txt`. https://github.com/luau-lang/luau/tree/0.695 |
| Rolldown 1.3.2 and Oxc 0.158.0 | Embedded TypeScript compiler and bundler | MIT; see the notice below. https://github.com/rolldown/rolldown https://github.com/oxc-project/oxc |
| TypeScript 6.0.2 and TypeScriptToLua 1.37.1 | Optional external TypeScript toolchain, pinned in `tools/scripts/typescript/package-lock.json` | Apache-2.0 (TypeScript), MIT (TypeScriptToLua); all dependency licenses retained in the installed toolchain. https://github.com/TypeScriptToLua/TypeScriptToLua |
| Node.js | Optional single-file authoring bundle only (`SC13_BUNDLE_TYPESCRIPT=ON`); excluded from the default runtime distribution | Preserve the complete official LICENSE for the executable's exact release as `licenses/node-LICENSE.txt`. https://github.com/nodejs/node |

The native installer copies the full MinHook and Dear ImGui licenses into
`simoder/licenses`. Developer tooling dependencies and external catalog importer notices are maintained in Simoder-DevTools.

The OpenSC5 and OpenSCP integrations are independently implemented importers
for external catalogs and JSON exports. Their source trees and catalogs are
not bundled as tracked project sources. Imported names, descriptions, comments,
and other data retain their source's terms; provenance hashes do not grant
redistribution rights. Users must check those terms before sharing imported data.

TOON parsing is a local implementation based on the public format specification,
not a bundled third-party parser dependency.

EA game binaries, package files, and game assets are excluded from the repository
and are not covered by Simoder's MIT license. Tests use synthetic fixtures.

Node.js is not required for TypeScript script mods; it remains a separate prerequisite for the existing Simoder-Base UI development build.
The optional `sc-converter-cli.exe` comes from Simoder-OpenSCP, built independently;
its full license bundle must be supplied through `SC13_RESOURCE_COMPILER_LICENSES`
when configuring its installation. No OpenSCP engine sources are copied here.
# toml++

The schema-three TOML parser includes the unmodified single-header toml++ v3.4.0
from https://github.com/marzer/tomlplusplus/tree/v3.4.0, under MIT.
Its license is preserved in `third_party/tomlplusplus/LICENSE` and installed with the runtime.

# Rolldown, Oxc and derived code

Copyright (c) 2024-present VoidZero Inc. & Contributors  
Copyright (c) 2023 Boshen  
Copyright (c) 2017 Rollup contributors  
Copyright (c) 2020 Evan Wallace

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
