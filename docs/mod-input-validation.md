# Stable mod input validation

`crates/simoder-mods/src/manifest/` owns validated input acquisition.
`load_stable_candidate` reads a candidate only when the input fingerprint before
and after parsing agree, with `CANDIDATE_STABILITY_ATTEMPTS` (two) attempts when
files change. Failure leaves lifecycle publication to the caller; the module does
not mutate activation order, persistent state or the patch registry.

The fingerprint is `ModFingerprint`, computed by `compute_definition_fingerprint`
over the manifest bytes and every bundled asset digest. Raw-resource identity
covers the manifest after validating the declared payload sizes and hashes.
Changing a payload without updating its declared hash fails validation. Retired
sidecar presence and separate override digests are not part of the current
revision contract.

ModManager owns lifecycle state and calls this module during discovery. UI pending
revisions and reload preconditions use the same digest. These revisions are opaque
tokens; clients must fetch the latest snapshot rather than construct tokens or
reuse tokens saved by an earlier runtime build.

This separation keeps filesystem validation and compilation independent of state
publication. It does not make filesystem inputs immutable: concurrent edits can
still invalidate a candidate and must be reported rather than partly activated.
