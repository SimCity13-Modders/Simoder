# Developer service mods

## Ownership boundary

`simoder-mods::manifest::authoring` parses a schema 2 (`simoder.authoring`)
manifest and validates the shape of the DevTools-owned `kind`, `serviceApiVersion`,
`[tools]` and `[[services]]` blocks: each must have the declared type, and
`serviceApiVersion` requires `kind = "developer-services"`. The runtime treats
those blocks as opaque and does not act on them. Descriptor validation, toolchain
layout, capability registration, the service supervisor and process ownership
belong to `Simoder-DevTools`; that repository owns the executable-service
implementation.

This separates manifest validation from executable-service ownership. It does
not implement the accepted [native MCP DevTool architecture](architecture/mcp-devtool.md)
or add a new manifest kind. The game runtime launches no developer service today:
apart from the TypeScript compiler worker, no child service process is created by
this repository.

Optional `[tools]` entries declare `compiler`, `resource-converter` or
`typescript-toolchain` as paths inside the owning package. Executable capabilities
must resolve to plain local EXE files; a TypeScript directory must contain
`build.mjs`. The DevTools packager performs those checks and registers a capability
only after all declared services start successfully. Disable and observed service
exit revoke the owner's capabilities. Conflicting owners are rejected
transactionally. Compilation path resolution is a separate integration step;
declaration alone does not replace the current ToolPath caller.

A developer service mod is installed under the game's `mods/` directory and is
inactive until explicitly enabled. When the service implementation runs, the
DevTools launcher owns its processes through a kill-on-close Windows Job Object;
disabling the mod stops its process tree and closing the game also ends its
children. Gameplay Luau scripts cannot launch processes.

The manifest uses the existing authoring envelope:

```toml
schemaVersion = 2
format = "simoder.authoring"
kind = "developer-services"
serviceApiVersion = 1

[metadata]
id = "simoder.devtools"
name = "Simoder Developer Tools"
version = "1.0.0"

[[services]]
id = "broker"
executable = "Broker/Simoder.DevBridge.exe"

[[services]]
id = "mcp"
executable = "MCP/Simoder.McpServer.exe"
arguments = ["--game-host"]
dependencies = ["broker"]
```

Executable paths must refer to plain local `.exe` files within the mod directory.
Dependencies refer to service IDs in the same manifest. The service contract
rejects missing dependencies, cycles, duplicate IDs and unsupported API versions
as one definition. Dependency order controls process launch order, not application
readiness; services must handle delayed IPC availability. Startup failure rolls
back all children already created. Services are never automatically restarted.
A launcher supplies `--parent-pid` and `--game-root`; manifests cannot override
these arguments.

After editing a service mod, disable and enable it to apply the new definition;
gameplay hot reload does not replace running executable services.

A developer-service mod cannot also declare gameplay scripts or resources.
The service API runs outside the gameplay sandbox: enable only developer packages
whose executable code you intend to run.
