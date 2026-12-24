#![allow(unsafe_code)]
#![allow(
    clippy::chunks_exact_to_as_chunks,
    clippy::manual_dangling_ptr,
    clippy::missing_transmute_annotations
)]

//! Pinned retail EAWebKit SDK calls and the game client's callback slots.

use std::ffi::{CStr, CString};
use std::mem::{size_of, transmute};
use std::sync::OnceLock;

use simoder_core::{Digest, Sha256};
use simoder_crash::config::{
    RETAIL_EAWEBKIT_DLL_SHA256, RETAIL_EXE_EAWEBKIT_CLIENT_VTABLE_RVA, RETAIL_SIMCITY_EXE_SHA256,
};
use windows_sys::Win32::System::LibraryLoader::GetProcAddress;

use crate::pe::resolve_eawebkit_client_global;
use crate::win32_hook_util::{read_bytes_exact, read_struct, snapshot_loaded_module};
use crate::win32_loader::{pin_proxy_code, query_module_filename};
use crate::win32_pointer_slot::compare_exchange_pointer_slot;

/// Opaque x86 SDK and callback pointers are valid only on the owning EAWebKit thread.
pub(super) type Callback = unsafe extern "thiscall-unwind" fn(usize, usize);

/// The public View parameters use the layout verified in the retail x86 replay.
#[repr(C)]
struct ViewParameters {
    display_surface: usize,
    hardware_renderer: usize,
    user_data: usize,
    width: i32,
    height: i32,
    background: u32,
    tile_size: i32,
    tiled: u8,
    discard_tiles: u8,
    cycle_focus: u8,
}

const _: () = assert!(size_of::<ViewParameters>() == 32);

/// Inspector open and close event records begin with the SDK's View/user-data pair.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct ViewEvent {
    pub(super) view: usize,
    user_data: usize,
}

const _: () = assert!(size_of::<ViewEvent>() == 8);

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct ProcessEvents {
    pub(super) target: ViewEvent,
    pub(super) frontend: ViewEvent,
}

const _: () = assert!(size_of::<ProcessEvents>() == 16);

/// The retained engine and game client pointers are from the pinned loaded retail modules.
pub(super) struct Api {
    dll: usize,
    exe: usize,
    client_global: usize,
    library: usize,
}

static API: OnceLock<Api> = OnceLock::new();
static HOOKS: OnceLock<Callbacks> = OnceLock::new();

/// Methods are checked against the slots measured with the real x86 SDK instance.
const LIBRARY_VTABLE: usize = 0x85C378;
const VIEW_VTABLE: usize = 0x85C2B8;
// The x86 MSVC call sites compiled against the EAWebKit SDK use byte offsets
// 64 for the narrow EvaluateJavaScript overload and 172 for ShowInspector.
const VIEW_EVALUATE_NARROW: (usize, usize) = (16, 0x5A2040);
const VIEW_SHOW_INSPECTOR: (usize, usize) = (43, 0x5A0D30);
const MAX_REPLY_UNITS: usize = 8 * 1024 * 1024;
// These prefixes were observed in the unpacked retail game process. The on-disk
// executable's callback bytes are packed, so the file digest cannot verify them.
const CALLBACK_SLOTS: [(usize, usize, &[u8]); 9] = [
    (
        2,
        0x6374A0,
        b"\x8b\x44\x24\x04\x8b\x48\x04\x89\x44\x24\x04\xe9\x90\xe2\xff\xff",
    ),
    (
        5,
        0x6374B0,
        b"\x8b\x44\x24\x04\x8b\x48\x04\x89\x44\x24\x04\xe9\xf0\xe2\xff\xff",
    ),
    (
        6,
        0x6374C0,
        b"\x8b\x44\x24\x04\x8b\x48\x04\x89\x44\x24\x04\xe9\xa0\xe3\xff\xff",
    ),
    (
        7,
        0x6375B0,
        b"\x8b\x44\x24\x04\x8b\x48\x04\x89\x44\x24\x04\xe9\xe0\xec\xff\xff",
    ),
    (
        8,
        0x6374D0,
        b"\x83\xec\x08\x8b\x44\x24\x0c\x89\x44\x24\x04\x8b\x40\x04\x89\x04\x24\xe8\xfa\xe6\x9c\xff",
    ),
    (
        10,
        0x637550,
        b"\x83\xec\x08\x8b\x44\x24\x0c\x89\x44\x24\x04\x8b\x40\x04\x89\x04\x24\xe8\x7a\xe6\x9c\xff",
    ),
    (
        13,
        0x637590,
        b"\x8b\x44\x24\x04\x8b\x48\x04\x8a\x50\x0c\x88\x91\x19\x01\x00\x00\xc2\x04\x00",
    ),
    (14, 0x6375C0, b"\x8b\x44\x24\x04\x50\xe8\xe6\xfc\xff\xff"),
    (
        15,
        0x637510,
        b"\x8b\x44\x24\x04\x56\x8b\x70\x04\x83\xbe\x48\x01\x00\x00\x00\x74\x2b",
    ),
];

// Instruction prefixes without PE base relocations, measured in the pinned EAWebKit
// file and checked again at the corresponding live executable addresses.
const SDK_FACTORY: (usize, &[u8]) = (0x5A4750, b"\xB8\x01\x00\x00\x00\x84\x05");
const SDK_METHODS: [(usize, &[u8]); 10] = [
    (
        0x5A12E0,
        b"\x83\xec\x0c\x56\x8b\xf1\x6a\x02\x8d\x4c\x24\x08\xe8\x0f\x55\x00",
    ),
    (
        0x5A1940,
        b"\x83\xec\x64\x56\x57\x8b\xf9\x6a\x02\x8d\x4c\x24\x0c\xe8\xae\x4e",
    ),
    (
        VIEW_EVALUATE_NARROW.1,
        b"\x83\xec\x08\x56\x8b\xf1\x6a\x02\x8d\x4c\x24\x0c\xe8\xaf\x47\x00",
    ),
    (
        VIEW_SHOW_INSPECTOR.1,
        b"\x51\x56\x8b\xf1\x6a\x02\x8d\x4c\x24\x08\xe8\xc1\x5a\x00\x00\x8b",
    ),
    (
        0x59A8A0,
        b"\x51\x56\x6a\x02\x8d\x4c\x24\x08\xe8\x53\xbf\x00\x00\xe8\xce\x9b",
    ),
    (
        0x59A8D0,
        b"\x51\x6a\x02\x8d\x4c\x24\x04\xe8\x24\xbf\x00\x00\x8b\x44\x24\x08",
    ),
    (
        0x59B440,
        b"\x51\x56\x6a\x02\x8d\x4c\x24\x08\xe8\xb3\xb3\x00\x00\x8b\x44\x24",
    ),
    (
        0x59AF20,
        b"\x51\x6a\x02\x8d\x4c\x24\x04\xe8\xd4\xb8\x00\x00\x8b\x4c\x24\x08",
    ),
    (
        0x59E150,
        b"\x8b\xc1\x8b\x48\x08\x8b\x40\x0c\x83\xf8\xff\x74\x05\x83\xf8\xf9",
    ),
    (
        0x59DDF0,
        b"\x83\xec\x0c\x8b\x41\x08\x8b\x51\x0c\x56\x89\x44\x24\x08\x8b\x41",
    ),
];

fn verify_live_code(
    module: &crate::win32_hook_util::OwnedModuleSnapshot,
    rva: usize,
    signature: &[u8],
) -> Result<(), String> {
    let code = rva
        .checked_sub(module.text_rva as usize)
        .and_then(|offset| module.text.get(offset..offset + signature.len()));
    if code != Some(signature) {
        return Err(format!(
            "Live EAWebKit Inspector code did not match at RVA {rva:#x}"
        ));
    }
    Ok(())
}

/// Resolve the Inspector SDK after confirming both loaded module files.
pub(super) fn api() -> Result<&'static Api, String> {
    if let Some(api) = API.get() {
        return Ok(api);
    }
    let exe = snapshot_loaded_module(None)?;
    let dll = snapshot_loaded_module(Some("EAWebKit.dll"))?;
    verify_file(exe.image_base as usize, RETAIL_SIMCITY_EXE_SHA256)?;
    verify_file(dll.image_base as usize, RETAIL_EAWEBKIT_DLL_SHA256)?;
    for (_, rva, signature) in CALLBACK_SLOTS {
        verify_live_code(&exe, rva, signature)?;
    }
    for (rva, signature) in SDK_METHODS.into_iter().chain([SDK_FACTORY]) {
        verify_live_code(&dll, rva, signature)?;
    }
    let client_global = resolve_eawebkit_client_global(
        dll.image_base,
        dll.text_rva,
        &dll.text,
        dll.rdata_rva,
        &dll.rdata,
    )
    .ok_or("EAWebKit client global was not resolved")?
    .client_global_ptr_va as usize;
    let base = dll.image_base as usize;
    // SAFETY: The owned module snapshot identifies the live DLL. Ordinal 1 is the SDK's
    // singleton getter and the export must match its verified retail address.
    let factory = unsafe { GetProcAddress(base as _, 1 as *const u8) }
        .filter(|&address| address as usize == base + SDK_FACTORY.0)
        .ok_or("EAWebKit SDK export does not match the retail profile")?;
    // SAFETY: The checked SDK export takes no arguments and returns a borrowed library instance.
    let library = unsafe { transmute::<_, unsafe extern "C" fn() -> usize>(factory)() };
    if read_struct::<usize>(library) != Some(base + LIBRARY_VTABLE) {
        return Err("EAWebKit SDK singleton vtable does not match".into());
    }
    Ok(API.get_or_init(|| Api {
        dll: base,
        exe: exe.image_base as usize,
        client_global,
        library,
    }))
}

fn verify_file(module: usize, expected: &str) -> Result<(), String> {
    let path =
        query_module_filename(module as _).ok_or("Cannot identify the loaded module file")?;
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    if format!("{:x}", Sha256::digest(bytes)) != expected {
        return Err("Unsupported EAWebKit Inspector module build".into());
    }
    Ok(())
}

impl Api {
    /// Validate the game or auxiliary View before invoking its SDK methods.
    pub(super) fn validate_view(&self, view: usize) -> Result<(), String> {
        if read_struct::<usize>(view) != Some(self.dll + VIEW_VTABLE) {
            return Err("EAWebKit View vtable does not match".into());
        }
        for (slot, rva) in [
            (1, 0x5A12E0),
            (13, 0x5A1940),
            VIEW_EVALUATE_NARROW,
            VIEW_SHOW_INSPECTOR,
        ] {
            self.method(view, slot, rva)?;
        }
        Ok(())
    }

    fn method(&self, object: usize, slot: usize, rva: usize) -> Result<usize, String> {
        let expected = self.dll + rva;
        if read_struct::<usize>(object).and_then(|table| read_struct::<usize>(table + slot * 4))
            != Some(expected)
        {
            return Err(format!("EAWebKit SDK method did not match at slot {slot}"));
        }
        Ok(expected)
    }

    /// Allocate the hidden software View without supplying game-owned callback data.
    pub(super) fn create_view(&self) -> Result<usize, String> {
        let create = self.method(self.library, 8, 0x59A8A0)?;
        // SAFETY: Library and CreateView are from the pinned SDK profile.
        let view = unsafe {
            transmute::<_, unsafe extern "thiscall-unwind" fn(usize) -> usize>(create)(self.library)
        };
        if view == 0 {
            return Err("EAWebKit could not allocate the Inspector View".into());
        }
        Ok(view)
    }

    /// Initialize a freshly allocated View after marking it as auxiliary for callbacks.
    pub(super) fn initialize_view(&self, view: usize) -> Result<(), String> {
        self.validate_view(view)?;
        let parameters = ViewParameters {
            display_surface: 0,
            hardware_renderer: 0,
            user_data: 0,
            width: 160,
            height: 120,
            background: u32::MAX,
            tile_size: 512,
            tiled: 0,
            discard_tiles: 1,
            cycle_focus: 0,
        };
        let init = self.method(view, 1, 0x5A12E0)?;
        // SAFETY: View was allocated by this SDK, the parameter record has the verified x86
        // layout, and this call runs on the thread that owns the SDK.
        let initialized = unsafe {
            transmute::<_, unsafe extern "thiscall-unwind" fn(usize, &ViewParameters) -> u8>(init)(
                view,
                &parameters,
            )
        };
        if initialized == 0 {
            return Err("EAWebKit could not initialize the Inspector View".into());
        }
        Ok(())
    }

    /// Release a View after the engine's DestroyView callback has unwound.
    pub(super) fn destroy_view(&self, view: usize) -> Result<(), String> {
        let destroy = self.method(self.library, 9, 0x59A8D0)?;
        // SAFETY: The caller owns an allocated, retired View on the SDK thread.
        unsafe {
            transmute::<_, unsafe extern "thiscall-unwind" fn(usize, usize)>(destroy)(
                self.library,
                view,
            )
        };
        Ok(())
    }

    /// Open the Inspector or close its controller on the live game View.
    pub(super) fn show_inspector(&self, view: usize, show_inspector: bool) -> Result<(), String> {
        let (slot, rva) = VIEW_SHOW_INSPECTOR;
        let show = self.method(view, slot, rva)?;
        // SAFETY: ShowInspector receives one bool stack word and synchronously calls the host.
        unsafe {
            transmute::<_, unsafe extern "thiscall-unwind" fn(usize, bool)>(show)(
                view,
                show_inspector,
            )
        };
        Ok(())
    }

    /// Load trusted substitute content while native navigation remains blocked.
    pub(super) fn set_html(&self, view: usize, html: &[u8]) -> Result<(), String> {
        let load = self.method(view, 13, 0x5A1940)?;
        // SAFETY: SetHtml copies these live, length-delimited bytes on the owning thread.
        unsafe {
            transmute::<_, unsafe extern "thiscall-unwind" fn(usize, *const u8, usize, usize)>(load)(
                view,
                html.as_ptr(),
                html.len(),
                0,
            )
        };
        Ok(())
    }

    /// Execute a trusted shim call in the auxiliary document.
    pub(super) fn evaluate(&self, view: usize, script: &CStr) -> Result<(), String> {
        self.eval(view, script, 0)
    }

    fn eval(&self, view: usize, script: &CStr, result: usize) -> Result<(), String> {
        let (slot, rva) = VIEW_EVALUATE_NARROW;
        let eval = self.method(view, slot, rva)?;
        // SAFETY: The auxiliary View, C string and optional SDK value live across the call.
        let ok =
            unsafe {
                transmute::<_, unsafe extern "thiscall-unwind" fn(usize, *const i8, usize) -> u8>(
                    eval,
                )(view, script.as_ptr(), result)
            };
        if ok == 0 {
            return Err("EAWebKit Inspector shim evaluation failed".into());
        }
        Ok(())
    }

    /// Copy the auxiliary document's JSON batch before releasing its SDK value.
    pub(super) fn evaluate_text(&self, view: usize, source: &str) -> Result<String, String> {
        let script = CString::new(source).map_err(|error| error.to_string())?;
        let create = self.method(self.library, 27, 0x59B440)?;
        let destroy = self.method(self.library, 28, 0x59AF20)?;
        // SAFETY: These SDK library methods allocate/free the value for this live View.
        let value = unsafe {
            transmute::<_, unsafe extern "thiscall-unwind" fn(usize, usize) -> usize>(create)(
                self.library,
                view,
            )
        };
        if value == 0 {
            return Err("EAWebKit could not allocate the Inspector result".into());
        }
        let result = self
            .eval(view, &script, value)
            .and_then(|()| self.copy_string(value));
        // SAFETY: Paired with the allocation above. The copied bytes have independent ownership.
        unsafe {
            transmute::<_, unsafe extern "thiscall-unwind" fn(usize, usize)>(destroy)(
                self.library,
                value,
            )
        };
        result
    }

    fn copy_string(&self, value: usize) -> Result<String, String> {
        let kind = self.method(value, 1, 0x59E150)?;
        let get = self.method(value, 14, 0x59DDF0)?;
        // SAFETY: Type takes no arguments; StringType is enum value 4 in this SDK.
        if unsafe { transmute::<_, unsafe extern "thiscall-unwind" fn(usize) -> u32>(kind)(value) }
            != 4
        {
            return Err("EAWebKit Inspector returned a non-string packet".into());
        }
        let mut units = 0usize;
        // SAFETY: GetStringValue fills the length and returns SDK-owned UTF-16 data.
        let ptr = unsafe {
            transmute::<_, unsafe extern "thiscall-unwind" fn(usize, &mut usize) -> usize>(get)(
                value, &mut units,
            )
        };
        if units == 0 {
            return Ok(String::new());
        }
        if units > MAX_REPLY_UNITS {
            return Err("EAWebKit Inspector reply exceeds its size limit".into());
        }
        let mut bytes = vec![0; units * 2];
        if !read_bytes_exact(ptr, &mut bytes) {
            return Err("EAWebKit Inspector string is unreadable".into());
        }
        let words = bytes
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect::<Vec<_>>();
        String::from_utf16(&words).map_err(|error| error.to_string())
    }

    /// Install only the observed client slots, leaving the other EAWebKit callbacks with the game.
    pub(super) fn install(&self, replacements: &[(usize, Callback)]) -> Result<(), String> {
        let receiver =
            read_struct::<usize>(self.client_global).ok_or("EAWebKit client is not initialized")?;
        let table = self.exe + RETAIL_EXE_EAWEBKIT_CLIENT_VTABLE_RVA as usize;
        if read_struct::<usize>(receiver) != Some(table) {
            return Err("EAWebKit game client vtable does not match".into());
        }
        let expected = CALLBACK_SLOTS.map(|(slot, rva, _)| (slot, self.exe + rva));
        if replacements.len() != expected.len()
            || !replacements
                .iter()
                .zip(expected)
                .all(|((slot, _), (verified, _))| *slot == verified)
        {
            return Err("EAWebKit Inspector callback profile mismatch".into());
        }
        let installed = HOOKS.get().is_some();
        for (&(slot, hook), (_, original)) in replacements.iter().zip(expected) {
            let current = read_struct::<usize>(table + slot * 4);
            if current != Some(original) && !(installed && current == Some(hook as usize)) {
                return Err(format!("EAWebKit game callback {slot} has changed"));
            }
        }
        if !pin_proxy_code(replacements[0].1 as *const ()) {
            return Err("Could not pin EAWebKit Inspector callbacks".into());
        }
        HOOKS.get_or_init(|| Callbacks {
            originals: expected,
        });
        for (&(slot, hook), (_, original)) in replacements.iter().zip(expected) {
            // SAFETY: Slot and original target are in the verified game vtable and the new
            // callback is pinned. An installed callback with no active session only forwards.
            let result = unsafe {
                compare_exchange_pointer_slot(table + slot * 4, original, hook as usize)
            }?;
            if !result.protection_restored || ![original, hook as usize].contains(&result.previous)
            {
                return Err(format!(
                    "EAWebKit game callback {slot} could not be installed"
                ));
            }
        }
        Ok(())
    }
}

struct Callbacks {
    originals: [(usize, usize); 9],
}

/// Forward an ordinary game invocation with its original receiver and event pointer.
pub(super) fn forward(slot: usize, receiver: usize, event: usize) {
    if let Some(address) = HOOKS.get().and_then(|hooks| {
        hooks
            .originals
            .iter()
            .find(|(index, _)| *index == slot)
            .map(|(_, address)| *address)
    }) {
        // SAFETY: The original was captured from the verified callback profile and both ABI
        // arguments are those supplied to this replacement by the engine.
        unsafe { transmute::<_, Callback>(address)(receiver, event) };
    }
}

/// Supply the created view for the inspector-open notification only.
pub(super) fn set_created_view(event: usize, view: usize) {
    // SAFETY: CreateViewInfo is a live engine out-parameter. Its third pointer is mpCreatedView.
    unsafe { ((event + 8) as *mut usize).write(view) };
}

/// Block an auxiliary view request before the engine consults the filesystem or network.
pub(super) fn deny_navigation(event: usize) {
    // Verified SDK x86 LinkNotificationInfo offsets from the navigation-block replay.
    if read_struct::<u32>(event + 592) == Some(1) {
        // SAFETY: The engine is awaiting the bool response in this live LinkNotificationInfo.
        unsafe { ((event + 596) as *mut u8).write(1) };
    }
}
