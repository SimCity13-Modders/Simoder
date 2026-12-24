//! Apply the prepared fixed-base patch batch after the trampoline page is sealed.
//!
//! Every write here happens only after all trampolines and `ORIG_*` slots are prepared and the
//! trampoline page is sealed `PAGE_EXECUTE_READ` (W^X). The batch count is accumulated from the
//! patches that actually succeeded so a mid-sequence failure remains observable.

use super::super::{apply_entry_detour, apply_hook, patch_imm32, write_detour_jump};
use super::PreparedBootstrap;

/// Write the prepared detours, stubs, operand redirects and IAT slot, counting each success.
pub(super) fn apply_bootstrap(
    installed: &mut usize,
    prepared: &PreparedBootstrap,
) -> Result<(), String> {
    for stub in &prepared.stubs {
        // SAFETY: `stub.site_va` and `stub.stolen_len` identify verified `10.3.6.0` instruction
        // bytes and `stub.target` lives on the sealed executable trampoline page.
        apply_hook(installed, unsafe {
            write_detour_jump(stub.site_va, stub.stolen_len, stub.target)
        })?;
    }
    for detour in &prepared.entry_detours {
        // SAFETY: The entry site was prefix-verified against `10.3.6.0`; `apply_entry_detour`
        // prepares the hooks-v2 destination and emits the `E9` detour under the slot writer lock.
        unsafe {
            apply_entry_detour(
                installed,
                detour.seam,
                detour.site_va,
                detour.stolen_len,
                detour.loader_hook,
            )
        }?;
    }
    for patch in &prepared.imm32 {
        // SAFETY: `patch.site_va` is a verified 4-byte immediate/displacement operand in `.text`.
        apply_hook(installed, unsafe {
            patch_imm32(patch.site_va, patch.value)
        })?;
    }
    if let Some(iat) = prepared.iat {
        apply_hook(
            installed,
            crate::region_engine::d3dx_iat::install_iat_seam(iat.slot_va, iat.image_base),
        )?;
    }
    Ok(())
}
