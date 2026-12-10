# Runtime builds and releases

What changed in this line is recorded in [changelog.md](changelog.md).

The CI workflow builds the integrated Windows x86 runtime and runs the synthetic
tests on Windows 2022. It runs the full `cargo test --workspace` suite (x64 plus
the `i686-pc-windows-msvc` target), stages the release DLL with the license files
in a fresh `build/staged` directory, and records the DLL SHA-256 in
`SHA256SUMS.txt`. It does not install Node.js or ship authoring workers, examples
or developer services.

The release workflow runs on pushed `vMAJOR.MINOR.PATCH` tags, with an optional
prerelease suffix. It invokes the same CI workflow, downloads the tested artifact
from that exact workflow run, rechecks its checksum/layout and publishes:

- `d3d9.dll`: the only game installation binary.
- `SHA256SUMS.txt`: SHA-256 for that DLL.
- `licenses.zip`: dependency licenses and notices, retained with the distribution.

Only the publishing job receives repository write permission. The workflow
requires an existing remote tag rather than creating one. Prerelease tags produce
prereleases. Existing releases are not overwritten; after a failed upload inspect
any draft before retrying. No workflow step installs the DLL into a user's game.

Publishing requires explicitly committing and pushing the intended changes/tag.
Preparing these workflow files locally does not publish anything. A successful
GitHub run must be verified separately from local builds and live-game acceptance.

## Where the version comes from

`vMAJOR.MINOR.PATCH` is the release tag; the crate version lives in
`[workspace.package].version` in the root `Cargo.toml` and flows into every crate and the DLL through
`version.workspace = true`. The two are separate, so the tag is the product identity and the crate
version is the crate identity.

Three facts follow from the current tree, and they are stated here because support and issue reports
depend on them:

- The shipped `d3d9.dll` carries **no** version resource — there is no `.rc` `VERSIONINFO` block — so a
  build cannot be identified from the binary's properties dialog. Its identity is the SHA-256 recorded in
  `SHA256SUMS.txt`, which is why every report asks for the hash.
- `Simoder-Base` and `Simoder-DevTools` version themselves in their own manifests (`mod.toml`,
  `Cargo.toml`); they are not derived from this workspace.
- The alpha line uses one product number: `0.4.0` is the workspace version and the release line, so the
  tag `v0.4.0` and every crate agree. `Simoder-Base` and `Simoder-DevTools` must be raised to the same
  number in their own repositories before that release; until they are, a distribution would mix 0.4.0
  with 0.2.x components.

GitHub CLI behavior is documented in [release create](https://cli.github.com/manual/gh_release_create).
