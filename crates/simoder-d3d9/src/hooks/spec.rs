#![forbid(unsafe_code)]

//! Build-pinned target resolution for engine hooks.
//!
//! A seam is data, not code. A [`TargetSpec`] names the [`InstallKind`] of one native target and
//! holds an ordered list of [`TargetProfile`]s; each profile binds a build identity to a
//! resolution chain evaluated by [`simoder_core::resolve_symbol`]. Resolution therefore reuses the
//! verified strategies already in `simoder-core` — a verified RVA hint, a unique masked signature,
//! a string-xref getter, or a fallback chain — and fails closed on any absence or ambiguity.
//!
//! # Build policy
//!
//! [`resolve_target`] classifies a loaded module against a spec in three tiers:
//!
//! * `pinned` — a [`BuildMatcher::Pinned`] profile's SHA-256 matches the module; the declared
//!   chain (normally a verified RVA hint) is authoritative and the result reports
//!   [`ResolvedTarget::shifted`]` == false`.
//! * `shifted` — no pinned SHA matches, but a [`BuildMatcher::Shifted`] profile resolves uniquely;
//!   the result reports `shifted == true` so a caller can log the deviation.
//! * `unknown` — no profile matched, or none resolved uniquely; [`resolve_target`] returns
//!   [`TargetError`] and the caller must refuse the whole batch.
//!
//! The region catalogue declares only `pinned` profiles today, so live behaviour is unchanged;
//! `shifted` is exercised by tests and becomes reachable in production only when a domain module
//! authors a signature/fallback profile for a build it actually supports.

use simoder_core::{LoadedModuleView, ResolutionMethod, ResolutionStrategy, resolve_symbol};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

/// How one resolved native target is installed.
///
/// This is the closed vocabulary shared by the seam catalogue, the resolution layer and the
/// installer dispatch. The region catalogue emits only [`InstallKind::EntryDetour`] and
/// [`InstallKind::OperandPatch`] today; the remaining kinds are produced by the mechanism
/// primitives and the cross-module seams that land with the memory-primitive consolidation
/// the detour/relocation work and the EAWebKit clock seam
/// The enum stays closed so a new installation shape is an explicit, fail-closed change
/// instead of a runtime guess.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Display,
    EnumString,
    IntoStaticStr,
    VariantArray,
)]
#[strum(serialize_all = "camelCase")]
pub enum InstallKind {
    /// Procedure entry: a `Pre`/`Post` detour with a trampoline can wrap the call boundary.
    EntryDetour,
    /// Call-site or immediate-operand seam patched in place by the loader.
    OperandPatch,
    /// Read/write data slot at a verified address (for example the EAWebKit `lastTime` double).
    DataSlot,
    /// Pointer-sized dispatch slot whose live value must equal the verified original target.
    PointerSlot,
    /// Import-address-table slot, patched by the loader's IAT hook.
    IatSlot,
    /// Virtual-method table slot, patched by the loader's vtable hook.
    VtableSlot,
}

impl InstallKind {
    /// Whether this kind resolves to a pointer-sized slot (a [`ResolvedLocation::Slot`]) rather
    /// than a plain code/data address.
    pub const fn is_slot(self) -> bool {
        matches!(self, Self::PointerSlot | Self::VtableSlot | Self::IatSlot)
    }
}

/// Which build a [`TargetProfile`] accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildMatcher {
    /// Match a module by exact SHA-256 hex; the declared chain is authoritative.
    Pinned(&'static str),
    /// Accept a non-pinned build when every strategy in the chain resolves uniquely.
    Shifted,
}

/// One resolution path for one build identity.
#[derive(Debug, Clone)]
pub struct TargetProfile {
    /// Build the profile accepts.
    pub build: BuildMatcher,
    /// Ordered strategies evaluated until one resolves uniquely.
    pub chain: Vec<ResolutionStrategy<'static>>,
}

impl TargetProfile {
    /// A `pinned` profile resolving by verified RVA hint against a named build.
    ///
    /// This is the module-agnostic entry point: a non-retail module (e.g. `EAWebKit.dll`) authors
    /// its own pinned profile with its build SHA-256.
    pub fn pinned_hint_for(build_sha: &'static str, rva: u32, prefix: &'static [u8]) -> Self {
        Self {
            build: BuildMatcher::Pinned(build_sha),
            chain: vec![ResolutionStrategy::VerifiedHint {
                rva,
                expected_prefix: prefix,
            }],
        }
    }

    /// A `pinned` profile resolving by verified RVA hint against the retail `SimCity.exe` build.
    pub fn pinned_hint(rva: u32, prefix: &'static [u8]) -> Self {
        Self::pinned_hint_for(simoder_scripting::RETAIL_SIMCITY_EXE_SHA256, rva, prefix)
    }
}

/// A named native target and the ordered build profiles that resolve it.
#[derive(Debug, Clone)]
pub struct TargetSpec {
    /// How the resolved target is installed.
    pub kind: InstallKind,
    /// RVA of the pointer-sized slot for [`InstallKind::PointerSlot`], [`InstallKind::VtableSlot`]
    /// and [`InstallKind::IatSlot`]; `None` for address-resolved kinds.
    pub slot_rva: Option<u32>,
    /// Build profiles, evaluated in order; the first matching build is authoritative.
    pub profiles: Vec<TargetProfile>,
}

impl TargetSpec {
    /// Build an address-resolved spec from an installation kind and its profiles.
    pub fn new(kind: InstallKind, profiles: Vec<TargetProfile>) -> Self {
        Self {
            kind,
            slot_rva: None,
            profiles,
        }
    }

    /// Build a slot-resolved spec: a pointer-sized slot at `slot_rva` whose live value is verified
    /// against the chain-resolved target at installation time.
    pub fn slot(kind: InstallKind, slot_rva: u32, profiles: Vec<TargetProfile>) -> Self {
        Self {
            kind,
            slot_rva: Some(slot_rva),
            profiles,
        }
    }
}

/// The resolved location of a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedLocation {
    /// A plain code or data address.
    Address(u32),
    /// A pointer-sized dispatch slot. `slot_va` is the slot's address and `original_va` the
    /// expected original target; the installer verifies the slot still holds `original_va` before
    /// swapping it (compare-and-exchange), so resolution never reads the live slot.
    Slot {
        /// Address of the pointer-sized dispatch slot.
        slot_va: u32,
        /// Expected original target value stored in the slot before installation.
        original_va: u32,
    },
}

impl ResolvedLocation {
    /// The address, when this location is an [`ResolvedLocation::Address`].
    pub fn as_address(self) -> Option<u32> {
        match self {
            Self::Address(va) => Some(va),
            Self::Slot { .. } => None,
        }
    }
}

/// A target resolved against a loaded module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedTarget {
    /// Installation shape of the resolved target.
    pub kind: InstallKind,
    /// Resolved location: an address for code/data kinds, a slot for the slot kinds.
    pub location: ResolvedLocation,
    /// Strategy that produced the resolution.
    pub method: ResolutionMethod,
    /// True when no pinned profile matched and a [`BuildMatcher::Shifted`] profile resolved it.
    pub shifted: bool,
}

/// Why a target could not be resolved against a loaded module.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TargetError {
    /// No profile matched the loaded module's build.
    #[error("no build profile matched the loaded module (build {0})")]
    UnsupportedBuild(String),
    /// A profile declared an empty resolution chain (an authoring invariant violation).
    #[error("target declared an empty resolution chain")]
    EmptyChain,
    /// Every strategy in the selected chain failed to match uniquely.
    #[error("no resolution strategy matched uniquely")]
    NotFound,
    /// A slot installation kind was declared without a slot RVA (an authoring invariant violation).
    #[error("slot installation kind {0} requires a slot RVA")]
    MissingSlot(InstallKind),
}

/// Resolve one target against a loaded module and build identity.
///
/// The first profile whose build matches the module is selected: a [`BuildMatcher::Pinned`]
/// profile whose SHA-256 equals `build_sha_hex` (case-insensitive), otherwise the first
/// [`BuildMatcher::Shifted`] profile. The profile's chain is evaluated in order and the first
/// unique match wins. Slot kinds resolve the slot's address as `image_base + slot_rva` and pair it
/// with the chain-resolved original target; the live slot is not read here. Fails closed with
/// [`TargetError`] when no profile matches, the chain is empty, a slot kind lacks its RVA, or no
/// strategy matches uniquely.
pub fn resolve_target(
    view: &LoadedModuleView<'_>,
    build_sha_hex: &str,
    spec: &TargetSpec,
) -> Result<ResolvedTarget, TargetError> {
    let (profile, shifted) = select_profile(spec, build_sha_hex)?;
    if profile.chain.is_empty() {
        return Err(TargetError::EmptyChain);
    }
    for strategy in &profile.chain {
        if let Some(symbol) = resolve_symbol(view, strategy) {
            let location = if spec.kind.is_slot() {
                let slot_rva = spec.slot_rva.ok_or(TargetError::MissingSlot(spec.kind))?;
                ResolvedLocation::Slot {
                    slot_va: view
                        .image_base
                        .checked_add(slot_rva)
                        .ok_or(TargetError::NotFound)?,
                    original_va: symbol.va,
                }
            } else {
                ResolvedLocation::Address(symbol.va)
            };
            return Ok(ResolvedTarget {
                kind: spec.kind,
                location,
                method: symbol.method,
                shifted,
            });
        }
    }
    Err(TargetError::NotFound)
}

/// Select the authoritative profile for `build_sha_hex`, reporting whether it is the `shifted` path.
fn select_profile<'a>(
    spec: &'a TargetSpec,
    build_sha_hex: &str,
) -> Result<(&'a TargetProfile, bool), TargetError> {
    for profile in &spec.profiles {
        if let BuildMatcher::Pinned(sha) = profile.build
            && sha.eq_ignore_ascii_case(build_sha_hex)
        {
            return Ok((profile, false));
        }
    }
    for profile in &spec.profiles {
        if matches!(profile.build, BuildMatcher::Shifted) {
            return Ok((profile, true));
        }
    }
    Err(TargetError::UnsupportedBuild(build_sha_hex.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::seams::RegionSeam;
    use simoder_core::{LoadedModuleView, ResolutionMethod};
    use strum::VariantArray;

    const RETAIL_SHA: &str = simoder_scripting::RETAIL_SIMCITY_EXE_SHA256;
    const OTHER_SHA: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    /// A minimal `.text`-only module view with `image_base + text_rva` as the code origin.
    fn view(image_base: u32, text_rva: u32, text: &[u8]) -> LoadedModuleView<'_> {
        LoadedModuleView {
            image_base,
            text_rva,
            text,
            rdata_rva: 0,
            rdata: &[],
        }
    }

    /// A spec with a single pinned profile and a verified-hint chain.
    fn pinned_hint_spec(rva: u32, prefix: &'static [u8]) -> TargetSpec {
        TargetSpec::new(
            InstallKind::EntryDetour,
            vec![TargetProfile::pinned_hint(rva, prefix)],
        )
    }

    #[test]
    fn pinned_profile_resolves_by_verified_hint() {
        let text = [0x90, 0x90, 0x53, 0x55, 0x56, 0x57, 0x90];
        let spec = pinned_hint_spec(0x1002, &[0x53, 0x55, 0x56, 0x57]);
        let resolved = resolve_target(&view(0x0040_0000, 0x1000, &text), RETAIL_SHA, &spec)
            .expect("pinned hint must resolve");

        assert_eq!(resolved.location, ResolvedLocation::Address(0x0040_1002));
        assert_eq!(resolved.method, ResolutionMethod::VerifiedHint);
        assert!(!resolved.shifted);
        assert_eq!(resolved.kind, InstallKind::EntryDetour);
    }

    #[test]
    fn shifted_profile_resolves_by_signature_when_no_pinned_sha_matches() {
        let text = [0x90, 0x90, 0xDE, 0xAD, 0xBE, 0xEF, 0x90, 0x90];
        let spec = TargetSpec::new(
            InstallKind::EntryDetour,
            vec![
                TargetProfile {
                    build: BuildMatcher::Pinned(OTHER_SHA),
                    chain: vec![ResolutionStrategy::VerifiedHint {
                        rva: 0x1000,
                        expected_prefix: &[0x90],
                    }],
                },
                TargetProfile {
                    build: BuildMatcher::Shifted,
                    chain: vec![ResolutionStrategy::UniqueSignature {
                        pattern: "DE AD BE EF",
                        result_offset: 0,
                    }],
                },
            ],
        );
        let resolved = resolve_target(&view(0x0040_0000, 0x1000, &text), RETAIL_SHA, &spec)
            .expect("shifted signature must resolve");

        assert_eq!(resolved.location, ResolvedLocation::Address(0x0040_1002));
        assert_eq!(resolved.method, ResolutionMethod::UniqueSignature);
        assert!(resolved.shifted);
    }

    #[test]
    fn unsupported_build_fails_closed_when_no_profile_matches() {
        let text = [0x53, 0x55, 0x56];
        let spec = TargetSpec::new(
            InstallKind::EntryDetour,
            vec![TargetProfile {
                build: BuildMatcher::Pinned(OTHER_SHA),
                chain: vec![ResolutionStrategy::VerifiedHint {
                    rva: 0x1000,
                    expected_prefix: &[0x53],
                }],
            }],
        );

        assert_eq!(
            resolve_target(&view(0x0040_0000, 0x1000, &text), RETAIL_SHA, &spec),
            Err(TargetError::UnsupportedBuild(RETAIL_SHA.to_owned()))
        );
    }

    #[test]
    fn not_found_fails_closed_when_the_hint_prefix_mismatches() {
        let text = [0x53, 0x55, 0x56];
        let spec = pinned_hint_spec(0x1000, &[0x53, 0x55, 0x99]);

        assert_eq!(
            resolve_target(&view(0x0040_0000, 0x1000, &text), RETAIL_SHA, &spec),
            Err(TargetError::NotFound)
        );
    }

    #[test]
    fn chain_falls_through_to_the_next_strategy() {
        let text = [0x90, 0x90, 0xDE, 0xAD, 0xBE, 0xEF];
        let spec = TargetSpec::new(
            InstallKind::EntryDetour,
            vec![TargetProfile {
                build: BuildMatcher::Pinned(RETAIL_SHA),
                chain: vec![
                    ResolutionStrategy::VerifiedHint {
                        rva: 0x1000,
                        expected_prefix: &[0x53], // wrong prefix
                    },
                    ResolutionStrategy::UniqueSignature {
                        pattern: "DE AD BE EF",
                        result_offset: 0,
                    },
                ],
            }],
        );

        let resolved = resolve_target(&view(0x0040_0000, 0x1000, &text), RETAIL_SHA, &spec)
            .expect("second strategy must resolve");
        assert_eq!(resolved.method, ResolutionMethod::UniqueSignature);
        assert_eq!(resolved.location, ResolvedLocation::Address(0x0040_1002));
        assert!(!resolved.shifted);
    }

    #[test]
    fn empty_chain_is_refused_as_an_authoring_error() {
        let text = [0x53, 0x55, 0x56];
        let spec = TargetSpec::new(
            InstallKind::EntryDetour,
            vec![TargetProfile {
                build: BuildMatcher::Pinned(RETAIL_SHA),
                chain: vec![],
            }],
        );

        assert_eq!(
            resolve_target(&view(0x0040_0000, 0x1000, &text), RETAIL_SHA, &spec),
            Err(TargetError::EmptyChain)
        );
    }

    #[test]
    fn region_seam_specs_resolve_identically_to_the_direct_hint() {
        // Every seam's `target_spec()` is a thin wrapper over the same verified-hint resolution
        // `resolve_retail` used before the spec layer existed, so the two paths must agree.
        let text_rva = 0x1000u32;
        let mut text = vec![0xCCu8; 0x0082_0000];
        for &seam in RegionSeam::VARIANTS
            .iter()
            .filter(|seam| !seam.install_kind().is_slot())
        {
            let (rva, prefix) = seam.retail_spec();
            let off = (rva - text_rva) as usize;
            text[off..off + prefix.len()].copy_from_slice(prefix);
        }
        let view = view(0x0040_0000, text_rva, &text);

        for &seam in RegionSeam::VARIANTS {
            let (rva, prefix) = seam.retail_spec();
            if seam.install_kind().is_slot() {
                // A dispatch slot cannot be prefix-verified against the executable's own image:
                // the pointer belongs to another module. Only its image-relative address resolves.
                assert!(
                    prefix.is_empty(),
                    "{seam} must declare no static slot prefix"
                );
                assert!(
                    simoder_core::resolve_symbol(
                        &view,
                        &ResolutionStrategy::VerifiedHint {
                            rva,
                            expected_prefix: prefix,
                        }
                    )
                    .is_none(),
                    "{seam}: a slot must not resolve through a verified-hint chain"
                );
                continue;
            }
            let expected = simoder_core::resolve_symbol(
                &view,
                &ResolutionStrategy::VerifiedHint {
                    rva,
                    expected_prefix: prefix,
                },
            )
            .expect("direct hint resolves")
            .va;
            let resolved =
                resolve_target(&view, RETAIL_SHA, &seam.target_spec()).expect("spec resolves");

            assert_eq!(
                resolved.location.as_address(),
                Some(expected),
                "{seam} spec diverges from the direct hint"
            );
            assert_eq!(resolved.method, ResolutionMethod::VerifiedHint);
            assert!(
                !resolved.shifted,
                "{seam} must resolve via the pinned profile"
            );
            assert_eq!(
                resolved.kind,
                if seam.is_procedure_entry() {
                    InstallKind::EntryDetour
                } else {
                    InstallKind::OperandPatch
                },
                "{seam} install kind disagrees with `is_procedure_entry`"
            );
        }
    }

    #[test]
    fn install_kind_partitions_the_catalogue_by_shape() {
        let (entries, rest): (Vec<RegionSeam>, Vec<RegionSeam>) = RegionSeam::VARIANTS
            .iter()
            .copied()
            .partition(|seam| seam.install_kind() == InstallKind::EntryDetour);
        let (slots, operands): (Vec<RegionSeam>, Vec<RegionSeam>) = rest
            .into_iter()
            .partition(|seam| seam.install_kind().is_slot());
        assert_eq!(entries.len(), 12, "twelve procedure-entry seams");
        assert_eq!(operands.len(), 38, "thirty-eight loader-patched seams");
        assert_eq!(slots, vec![RegionSeam::D3dxCompileShaderIat]);
        for seam in &entries {
            assert!(seam.is_procedure_entry());
        }
        for seam in &operands {
            assert!(!seam.is_procedure_entry());
            assert_eq!(seam.install_kind(), InstallKind::OperandPatch);
        }
        for seam in &slots {
            assert!(!seam.is_procedure_entry());
            assert_eq!(seam.install_kind(), InstallKind::IatSlot);
            assert!(
                seam.retail_spec().1.is_empty(),
                "{seam}: slot has no static prefix"
            );
        }
        assert_eq!(
            entries.len() + operands.len() + slots.len(),
            RegionSeam::VARIANTS.len()
        );
        assert_eq!(RegionSeam::VARIANTS.len(), 51, "51 catalogued seams");
    }

    #[test]
    fn install_kind_is_the_full_closed_vocabulary() {
        use InstallKind::*;
        assert_eq!(
            InstallKind::VARIANTS,
            &[
                EntryDetour,
                OperandPatch,
                DataSlot,
                PointerSlot,
                IatSlot,
                VtableSlot
            ]
        );
        // strum round-trips the camelCase names the mod-facing layer will use.
        for &kind in InstallKind::VARIANTS {
            let name: &'static str = (&kind).into();
            let parsed: InstallKind = name.parse().expect("closed kind parses");
            assert_eq!(parsed, kind, "{name} round-trips");
        }
    }

    #[test]
    fn slot_kind_resolves_to_a_slot_location() {
        let text = [0x90, 0x90, 0x53, 0x55, 0x56, 0x57, 0x90];
        // The slot lives at image_base + 0x2000; its expected target is the hint at 0x1002.
        let spec = TargetSpec::slot(
            InstallKind::IatSlot,
            0x2000,
            vec![TargetProfile::pinned_hint(
                0x1002,
                &[0x53, 0x55, 0x56, 0x57],
            )],
        );
        let resolved = resolve_target(&view(0x0040_0000, 0x1000, &text), RETAIL_SHA, &spec)
            .expect("slot must resolve");

        assert_eq!(
            resolved.location,
            ResolvedLocation::Slot {
                slot_va: 0x0040_2000,
                original_va: 0x0040_1002,
            }
        );
        assert_eq!(resolved.method, ResolutionMethod::VerifiedHint);
        assert_eq!(resolved.kind, InstallKind::IatSlot);
        assert!(resolved.location.as_address().is_none());
    }

    #[test]
    fn slot_kind_without_slot_rva_is_refused() {
        let text = [0x53, 0x55, 0x56];
        let spec = TargetSpec::new(
            InstallKind::VtableSlot,
            vec![TargetProfile::pinned_hint(0x1000, &[0x53])],
        );

        assert_eq!(
            resolve_target(&view(0x0040_0000, 0x1000, &text), RETAIL_SHA, &spec),
            Err(TargetError::MissingSlot(InstallKind::VtableSlot))
        );
    }
}
