# Single-DLL installation

The production package is the `simoder-d3d9` cdylib, built as
`target/i686-pc-windows-msvc/release/simoder_d3d9.dll` and installed under the
name `d3d9.dll`. The proxy, supported game hooks, mod lifecycle, Luau compiler/VM
and UI host are linked into this file. It does not extract executable
dependencies or examples. Node.js and developer services are not part of the
runtime distribution.

## Install, update and remove

1. Close SimCity.
2. Copy the built `simoder_d3d9.dll` beside the actual `SimCity.exe` and rename it
   to `d3d9.dll`; the expected layout is `<installation>/SimCity/SimCity.exe`
   and `<installation>/SimCity/d3d9.dll`.
3. Launch normally through EA App.

Preserve a foreign
`d3d9.dll`, such as a graphics mod: proxy chaining is unsupported. Updates replace
the DLL while the game is closed. Removing it stops automatic startup and retains
user mods/settings. Program Files installation can require administrator access.

## Generated data

For the supported EA layout, the installation root is the parent of the EXE
directory. `<installation>/simoder/` stores settings, state and logs;
`<installation>/mods/` contains user packages and immutable source caches.
These directories need write access for changes and compilation.

`simoder/proxy.disabled` disables runtime bootstrap on the next start while
graphics forwarding remains active. Bootstrap writes `simoder/logs/proxy-bootstrap.log`,
with a local application-data logging fallback. No bundle extraction directory
is used. Failure to validate the game executable leaves ordinary graphics
forwarding available rather than installing unsupported hooks.

## Build and checks

The workspace format crates (`dbpf`, `sc-properties`, `rw4`) and `sc-map` pin one public
OpenSCP git revision (`Fluffy-SC2013/fluffy-open-scp` `0a5b3f8a`); a clean build needs network
access or a populated Cargo git cache for the first fetch. After that first fetch the
`--offline` commands below work from the cache. The pin is temporary until OpenSCP publishes
its map/transport crate on crates.io (see `docs/changelog.md`).

```powershell
cargo build -p simoder-d3d9 --target i686-pc-windows-msvc --offline
```

Run the workspace tests with `cargo test --workspace --offline`. The integration
tests boot `IntegratedSimoderRuntime` against a temporary game directory with a
synthetic `SimCity.exe`, exercise the D3D9 forwarding table, and reject an
unsupported game build before any hook is installed. They do not launch the game
and do not need a display or a Direct3D device. These checks do not prove behavior
in an actual EA-launched city; live-game acceptance must be recorded separately.

Example mods and optional developer services are installed from DevTools. Luau
gameplay requires no external compiler. Optional TypeScript/native-resource
authoring remains separate from the one-DLL runtime installation.
