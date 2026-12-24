#define COBJMACROS
#include <d3d9.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

/* Shared C/Rust limits and the shadow-bank register table (single owner; see src/shared_limits.h). */
#include "shared_limits.h"

/**
 * @summary Pin every IDirect3DDevice9 COM vtable slot the production proxy and diagnostic lanes
 * touch (x86/x64 COM vtable pointer order).
 * @details Any SDK header drift fails compilation immediately instead of writing the wrong vtable
 * slot at runtime. Cross-checked against SimCity 10.3.6.0 live `.text`: `+0x16C` = slot 91
 * (`CreateVertexShader`), `+0x178` = slot 94 (`SetVertexShaderConstantF`), `+0x1A8` = slot 106
 * (`CreatePixelShader`). `IDirect3DStateBlock9::Apply` (state-block vtable slot 5) is pinned by a
 * separate assertion below because it lives on a different COM interface than the device.
 */
typedef char simoder_d3d9_vtable_abi_pinned[
    (offsetof(IDirect3DDevice9Vtbl, Reset) == 16 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, Present) == 17 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, CreateTexture) == 23 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, CreateRenderTarget) == 28 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, SetRenderTarget) == 37 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, GetRenderTarget) == 38 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, Clear) == 43 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, SetViewport) == 47 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, GetViewport) == 48 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, CreateStateBlock) == 59 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, EndStateBlock) == 61 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, GetTexture) == 64 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, SetTexture) == 65 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, DrawPrimitive) == 81 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, DrawIndexedPrimitive) == 82 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, CreateVertexShader) == 91 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, SetVertexShader) == 92 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, GetVertexShader) == 93 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, SetVertexShaderConstantF) == 94 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, CreatePixelShader) == 106 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, SetPixelShader) == 107 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, GetPixelShader) == 108 * sizeof(void *)
     && offsetof(IDirect3DDevice9Vtbl, SetPixelShaderConstantF) == 109 * sizeof(void *)) ? 1 : -1];

/** @summary Pin the one `IDirect3DStateBlock9` vtable slot the shadow override hooks. */
typedef char simoder_d3d9_stateblock_vtable_abi_pinned[
    (offsetof(IDirect3DStateBlock9Vtbl, Apply) == 5 * sizeof(void *)) ? 1 : -1];

/** @summary Managed COM method slot IDs (must match `D3d9HookSlot` in `device_proxy/mod.rs`). */
enum {
    SLOT_CREATE_DEVICE = 0,
    SLOT_PRESENT = 1,
    SLOT_SET_RENDER_TARGET = 2,
    SLOT_CREATE_TEXTURE = 3,
    SLOT_SET_TEXTURE = 4,
    SLOT_DRAW_PRIMITIVE = 5,
    SLOT_DRAW_INDEXED_PRIMITIVE = 6,
    SLOT_RESET = 7,
    SLOT_CLEAR = 8,
    SLOT_SET_VIEWPORT = 9,
    SLOT_CREATE_VERTEX_SHADER = 10,
    SLOT_SET_VS_CONST_F = 11,
    SLOT_SET_PS_CONST_F = 12,
    SLOT_CREATE_PIXEL_SHADER = 13,
    SLOT_SET_VERTEX_SHADER = 14,
    SLOT_APPLY_STATE_BLOCK = 15,
    SLOT_CREATE_STATE_BLOCK = 16,
    SLOT_END_STATE_BLOCK = 17,
    SLOT_CREATE_RENDER_TARGET = 18,
    SLOT_SET_PIXEL_SHADER = 19
};

/** @summary Thread-local re-entrancy depth guard preventing internal proxy D3D9 calls from re-triggering hooks. */
static __declspec(thread) int32_t simoder_in_proxy_call = 0;

/** @summary Install a COM vtable slot (when `slot != 0`) or lock-free lookup the saved original (`slot == 0`). */
typedef uintptr_t (__cdecl *slot_access)(uintptr_t slot, uintptr_t replacement, int32_t kind);

typedef void (__cdecl *proxy_device_event)(uintptr_t device);
typedef void (__cdecl *proxy_reset_after)(uintptr_t device, int32_t hr);
/** @summary No-argument state-change notification (`IDirect3DStateBlock9::Apply`). */
typedef void (__cdecl *proxy_void_event)(void);
/** @summary Failed D3D9 call (`hr < 0`) `(device, hresult, stage, width, height, format, pool)`. */
typedef void (__cdecl *proxy_dx_failure_event)(
    uintptr_t device, int32_t hresult, uint32_t stage, uint32_t width, uint32_t height,
    uint32_t format, uint32_t pool);
typedef void (__cdecl *proxy_create_texture_event)(
    uintptr_t device, uintptr_t texture, uint32_t width, uint32_t height,
    uint32_t levels, uint32_t usage, uint32_t format, uint32_t pool);
typedef void (__cdecl *proxy_set_rt_event)(uintptr_t device, uint32_t index, uintptr_t target);
typedef void (__cdecl *proxy_clear_event)(uintptr_t device, uint32_t count, uint32_t flags);
typedef void (__cdecl *proxy_set_viewport_event)(
    uintptr_t device, uint32_t x, uint32_t y, uint32_t width, uint32_t height);
typedef void (__cdecl *proxy_set_texture_event)(
    uintptr_t device, uint32_t sampler, uintptr_t texture);
typedef int32_t (__cdecl *proxy_draw_event)(
    uintptr_t device, uint32_t a, uint32_t b, uint32_t c,
    uint32_t d, uint32_t e, uint32_t f, uint32_t g);
/** @summary One shader creation decision: built-in baseline and/or bridge override bytecode. */
typedef struct {
    const uint32_t *baseline;
    const uint32_t *override_bytes;
    uint32_t baseline_len;
    uint32_t override_len;
    int32_t is_shadow;
    int32_t reserved;
} simoder_shader_selection;

typedef char simoder_shader_selection_size[
    (sizeof(simoder_shader_selection) == 2 * sizeof(void *) + 16) ? 1 : -1];

/** @summary One live shader alias entry (`stage`, `from`, `to`), shared with `swap::RawShaderAlias`. */
typedef struct {
    uint32_t stage;
    uintptr_t from;
    uintptr_t to;
} simoder_shader_alias;

typedef char simoder_shader_alias_size[
    (sizeof(simoder_shader_alias) == ((sizeof(uintptr_t) == 8) ? 24 : 12)) ? 1 : -1];

typedef int32_t (__cdecl *proxy_shader_create_event)(
    uintptr_t device, const uint32_t *bytecode, simoder_shader_selection *out);
/** @summary Created shader handle `(device, stage, handle, origin, override_hr, is_shadow)`. */
typedef void (__cdecl *proxy_shader_created_event)(
    uintptr_t device, uint32_t stage, uintptr_t handle, uint32_t origin,
    int32_t override_hr, int32_t is_shadow);
typedef int32_t (__cdecl *proxy_const_clamp_event)(
    uintptr_t device, uint32_t start_register, uint32_t vector4f_count);

typedef void (__cdecl *shadow_const_capture)(
    uintptr_t device, uint32_t kind, uint32_t start_register,
    uint32_t vector4f_count, const float *data);
typedef void (__cdecl *shadow_override_capture)(uintptr_t device);

/** @summary DX failure stage words (must match `DxStage::from_code` in `region_engine/load_diagnostics.rs`). */
#define DX_STAGE_PRESENT 0u
#define DX_STAGE_RESET 1u
#define DX_STAGE_CREATE_TEXTURE 2u
#define DX_STAGE_CREATE_RENDER_TARGET 3u
#define DX_STAGE_CREATE_SHADER 4u

/** @summary Shader stage words shared with `renderer_bridge::program::Stage::from_c_code`. */
#define SIMODER_SHADER_STAGE_VS 0u
#define SIMODER_SHADER_STAGE_PS 1u
/** @summary Created-shader origins shared with `renderer_bridge::ledger::HandleOrigin`. */
#define SIMODER_SHADER_ORIGIN_FUNCTION 0u
#define SIMODER_SHADER_ORIGIN_BASELINE 1u
#define SIMODER_SHADER_ORIGIN_OVERRIDE 2u

/** @summary Callback table published once by `device_proxy/native.rs`. */
typedef struct {
    proxy_device_event on_device_created;
    proxy_device_event on_reset_before;
    proxy_reset_after on_reset_after;
    proxy_device_event on_present_before;
    proxy_create_texture_event on_create_texture;
    proxy_set_rt_event on_set_render_target;
    proxy_clear_event on_clear;
    proxy_set_viewport_event on_set_viewport;
    proxy_set_texture_event on_set_texture;
    proxy_draw_event on_draw_primitive;
    proxy_draw_event on_draw_indexed_primitive;
    proxy_shader_create_event on_create_vertex_shader;
    proxy_shader_create_event on_create_pixel_shader;
    proxy_const_clamp_event on_set_vs_const_f;
    proxy_const_clamp_event on_set_ps_const_f;
    shadow_const_capture on_shadow_const;
    shadow_override_capture on_shadow_override;
    proxy_dx_failure_event on_dx_failure;
    proxy_shader_created_event on_shader_created;
    proxy_void_event on_state_block_applied;
} simoder_d3d9_proxy_callbacks;

typedef char simoder_proxy_callbacks_size[
    (sizeof(simoder_d3d9_proxy_callbacks) == 20 * sizeof(void *)) ? 1 : -1];

typedef HRESULT (STDMETHODCALLTYPE *create_device_proc)(
    IDirect3D9 *, UINT, D3DDEVTYPE, HWND, DWORD, D3DPRESENT_PARAMETERS *, IDirect3DDevice9 **);
typedef HRESULT (STDMETHODCALLTYPE *reset_proc)(IDirect3DDevice9 *, D3DPRESENT_PARAMETERS *);
typedef HRESULT (STDMETHODCALLTYPE *present_proc)(
    IDirect3DDevice9 *, const RECT *, const RECT *, HWND, const RGNDATA *);
typedef HRESULT (STDMETHODCALLTYPE *create_texture_proc)(
    IDirect3DDevice9 *, UINT, UINT, UINT, DWORD, D3DFORMAT, D3DPOOL,
    IDirect3DTexture9 **, HANDLE *);
typedef HRESULT (STDMETHODCALLTYPE *create_render_target_proc)(
    IDirect3DDevice9 *, UINT, UINT, D3DFORMAT, D3DMULTISAMPLE_TYPE, DWORD, BOOL,
    IDirect3DSurface9 **, HANDLE *);
typedef HRESULT (STDMETHODCALLTYPE *set_render_target_proc)(
    IDirect3DDevice9 *, DWORD, IDirect3DSurface9 *);
typedef HRESULT (STDMETHODCALLTYPE *clear_proc)(
    IDirect3DDevice9 *, DWORD, const D3DRECT *, DWORD, D3DCOLOR, float, DWORD);
typedef HRESULT (STDMETHODCALLTYPE *set_viewport_proc)(IDirect3DDevice9 *, const D3DVIEWPORT9 *);
typedef HRESULT (STDMETHODCALLTYPE *set_texture_proc)(
    IDirect3DDevice9 *, DWORD, IDirect3DBaseTexture9 *);
typedef HRESULT (STDMETHODCALLTYPE *draw_primitive_proc)(
    IDirect3DDevice9 *, D3DPRIMITIVETYPE, UINT, UINT);
typedef HRESULT (STDMETHODCALLTYPE *draw_indexed_primitive_proc)(
    IDirect3DDevice9 *, D3DPRIMITIVETYPE, INT, UINT, UINT, UINT, UINT);
typedef HRESULT (STDMETHODCALLTYPE *create_vertex_shader_proc)(
    IDirect3DDevice9 *, const DWORD *, IDirect3DVertexShader9 **);
typedef HRESULT (STDMETHODCALLTYPE *create_pixel_shader_proc)(
    IDirect3DDevice9 *, const DWORD *, IDirect3DPixelShader9 **);
typedef HRESULT (STDMETHODCALLTYPE *set_vertex_shader_proc)(
    IDirect3DDevice9 *, IDirect3DVertexShader9 *);
typedef HRESULT (STDMETHODCALLTYPE *set_pixel_shader_proc)(
    IDirect3DDevice9 *, IDirect3DPixelShader9 *);
typedef HRESULT (STDMETHODCALLTYPE *set_vs_const_f_proc)(
    IDirect3DDevice9 *, UINT, const float *, UINT);
typedef HRESULT (STDMETHODCALLTYPE *set_ps_const_f_proc)(
    IDirect3DDevice9 *, UINT, const float *, UINT);
typedef HRESULT (STDMETHODCALLTYPE *apply_state_block_proc)(IDirect3DStateBlock9 *);
typedef HRESULT (STDMETHODCALLTYPE *create_state_block_proc)(
    IDirect3DDevice9 *, D3DSTATEBLOCKTYPE, IDirect3DStateBlock9 **);
typedef HRESULT (STDMETHODCALLTYPE *end_state_block_proc)(
    IDirect3DDevice9 *, IDirect3DStateBlock9 **);

static slot_access dispatch_slot;
static uint32_t proxy_enabled_mask;
static simoder_d3d9_proxy_callbacks proxy_cb;
static int32_t shadow_capture_active;

/**
 * @summary Shadow-frustum VS value override: bound-vertex-shader gate state.
 * @details The override must know whether the *bound* vertex shader is the `shadowFrustumInfo` VS,
 * because the raw `(start=0, count=1)` upload alone is ambiguous (1086 non-shadow vs_3_0 programs
 * also bind `c0` with `count==1`). The set is
 * populated at `CreateVertexShader` from the Rust-side FNV-1a64 match (`on_create_vertex_shader`
 * returns the boolean through `out_is_shadow`) and consulted at
 * `SetVertexShader`/`SetVertexShaderConstantF` on the single D3D9 render thread. The ledger
 * bound `SHADOW_FRUSTUM_VS_MAX_HANDLES` lives in `shared_limits.h`.
 */
static IDirect3DVertexShader9 *current_vertex_shader;
static int32_t current_vertex_shader_is_shadow;
static IDirect3DVertexShader9 *shadow_vertex_shaders[SHADOW_FRUSTUM_VS_MAX_HANDLES];
static int32_t shadow_vertex_shader_count;
static IDirect3DVertexShader9 *shadow_identity_last;
static IDirect3DVertexShader9 *shadow_checked_handle;
static int32_t shadow_checked_is_shadow;

/* Forward declarations: the shadow-VS gate helpers are defined below, after the shader proxies. */
static int32_t is_shadow_vertex_shader(IDirect3DVertexShader9 *shader);
static void record_shadow_vertex_shader(IDirect3DVertexShader9 *shader);
static void remove_shadow_vertex_shader(IDirect3DVertexShader9 *shader);
static int32_t is_retail_identity(const float *v);
static void reset_shadow_shader_ledgers(void);
static uintptr_t translate_shader_handle(uint32_t stage, uintptr_t handle);
static void clear_shader_aliases(void);
static void forget_shader_aliases_for_handle(uint32_t stage, uintptr_t handle);
static void note_created_shader(uint32_t stage, uintptr_t handle, int32_t is_shadow);
static void translate_bound_shaders(IDirect3DDevice9 *device);

static simoder_shader_alias shader_aliases[SIMODER_SHADER_ALIAS_MAX];
static uint32_t shader_alias_count;

/** @summary Fixed-size open-addressed index size for `(stage, from) -> alias` lookups (`>= 4x` entries). */
#define SIMODER_SHADER_ALIAS_HASH_SIZE 4096u
/** @summary 1-based live alias table index per hash slot; 0 means empty. */
static uint16_t shader_alias_hash[SIMODER_SHADER_ALIAS_HASH_SIZE];
/** @summary Non-zero when `shader_alias_hash` matches the current `shader_aliases` table. */
static int32_t shader_alias_hash_valid;

typedef void (__cdecl *frame_sink)(
    uint64_t request, uint32_t width, uint32_t height, int32_t pitch, const uint8_t *pixels);
typedef int32_t (__cdecl *frame_interest)(void);
typedef uint64_t (__cdecl *frame_claim)(uintptr_t window, int32_t *copy_pixels);
typedef void (__cdecl *frame_finish)(uint64_t request, int32_t presented);

static frame_interest want_frame;
static frame_claim claim_frame;
static frame_sink send_frame;
static frame_finish finish_frame;

/**
 * @summary Copy the named swap chain's back buffer to CPU memory on the device thread.
 * @param request Identity of the pending capture.
 * @param device Live device that owns the swap chain.
 * @param swap_chain Live swap chain whose next presentation is being observed.
 * @param sink Synchronous receiver for borrowed pixels. A failure supplies no pixels.
 */
static void read_back(
    uint64_t request, IDirect3DDevice9 *device, IDirect3DSwapChain9 *swap_chain, frame_sink sink)
{
    IDirect3DSurface9 *back_buffer = NULL;
    IDirect3DSurface9 *resolved = NULL;
    IDirect3DSurface9 *staging = NULL;
    D3DSURFACE_DESC desc;
    D3DLOCKED_RECT locked;

    if (FAILED(IDirect3DSwapChain9_GetBackBuffer(swap_chain, 0, D3DBACKBUFFER_TYPE_MONO, &back_buffer))) {
        return;
    }
    if (FAILED(IDirect3DSurface9_GetDesc(back_buffer, &desc)) ||
        (desc.Format != D3DFMT_X8R8G8B8 && desc.Format != D3DFMT_A8R8G8B8) ||
        desc.Width == 0 || desc.Height == 0 ||
        (uint64_t)desc.Width * desc.Height > UINT64_C(16777216)) {
        goto release;
    }
    if (desc.MultiSampleType != D3DMULTISAMPLE_NONE &&
        (FAILED(IDirect3DDevice9_CreateRenderTarget(device, desc.Width, desc.Height, desc.Format,
            D3DMULTISAMPLE_NONE, 0, FALSE, &resolved, NULL)) ||
         FAILED(IDirect3DDevice9_StretchRect(device, back_buffer, NULL, resolved, NULL, D3DTEXF_NONE)))) {
        goto release;
    }
    if (FAILED(IDirect3DDevice9_CreateOffscreenPlainSurface(device, desc.Width, desc.Height,
            desc.Format, D3DPOOL_SYSTEMMEM, &staging, NULL)) ||
        FAILED(IDirect3DDevice9_GetRenderTargetData(device, resolved ? resolved : back_buffer, staging)) ||
        FAILED(IDirect3DSurface9_LockRect(staging, &locked, NULL, D3DLOCK_READONLY))) {
        goto release;
    }
    sink(request, desc.Width, desc.Height, locked.Pitch, (const uint8_t *)locked.pBits);
    IDirect3DSurface9_UnlockRect(staging);

release:
    if (staging) IDirect3DSurface9_Release(staging);
    if (resolved) IDirect3DSurface9_Release(resolved);
    IDirect3DSurface9_Release(back_buffer);
}
/* Runtime-armed generic render-capture primitives. The host diagnostic seam registers these
   callbacks only when an admitted diagnostic mod installs a capture sink; the static pointers stay
   NULL and `simoder_capture_armed` stays 0 in a default session, so every event path is inert.
   Selection, scheduling, encoding and file output belong to the diagnostic mod. */
typedef int32_t (__cdecl *rt_dump_interest)(uintptr_t device);
typedef uint64_t (__cdecl *rt_dump_accept)(
    uintptr_t render_target, uint32_t width, uint32_t height, uint32_t format);
typedef void (__cdecl *rt_dump_pixels)(
    uint64_t seq, uintptr_t render_target, uint32_t width, uint32_t height,
    uint32_t format, int32_t pitch, const uint8_t *pixels);
typedef void (__cdecl *rt_dump_failed)(uint64_t seq, int32_t stage);
typedef int32_t (__cdecl *rt_dump_bind)(
    uintptr_t device, uintptr_t render_target, uint32_t index,
    uint32_t width, uint32_t height, uint32_t format);
typedef int32_t (__cdecl *rt_dump_texture)(
    uintptr_t device, uintptr_t texture, uint32_t width, uint32_t height,
    uint32_t format, uint32_t usage, uint32_t pool, uint32_t levels);
typedef uint64_t (__cdecl *rt_dump_set_texture)(
    uintptr_t device, uintptr_t texture, uint32_t sampler, uint32_t width, uint32_t height,
    uint32_t format, uint32_t usage, uint32_t pool, uint32_t levels);

static rt_dump_interest dump_interest;
static rt_dump_accept dump_accept;
static rt_dump_pixels dump_pixels;
static rt_dump_failed dump_failed;
static rt_dump_bind dump_bind;
static rt_dump_texture dump_texture_seen;
static rt_dump_set_texture dump_set_texture_seen;
static int32_t simoder_capture_armed;

static void read_target(IDirect3DDevice9 *device, IDirect3DSurface9 *target, uint64_t seq)
{
    IDirect3DSurface9 *resolved = NULL;
    IDirect3DSurface9 *staging = NULL;
    D3DSURFACE_DESC desc;
    D3DLOCKED_RECT locked;

    if (!dump_pixels || !dump_failed) {
        return;
    }
    if (FAILED(IDirect3DSurface9_GetDesc(target, &desc)) || desc.Width == 0 || desc.Height == 0) {
        dump_failed(seq, 0);
        return;
    }
    if (desc.MultiSampleType != D3DMULTISAMPLE_NONE) {
        if (FAILED(IDirect3DDevice9_CreateRenderTarget(device, desc.Width, desc.Height, desc.Format,
                D3DMULTISAMPLE_NONE, 0, FALSE, &resolved, NULL))) {
            dump_failed(seq, 1);
            goto release;
        }
        if (FAILED(IDirect3DDevice9_StretchRect(device, target, NULL, resolved, NULL, D3DTEXF_NONE))) {
            dump_failed(seq, 2);
            goto release;
        }
    }
    if (FAILED(IDirect3DDevice9_CreateOffscreenPlainSurface(device, desc.Width, desc.Height,
            desc.Format, D3DPOOL_SYSTEMMEM, &staging, NULL))) {
        dump_failed(seq, 3);
        goto release;
    }
    if (FAILED(IDirect3DDevice9_GetRenderTargetData(device, resolved ? resolved : target, staging))) {
        dump_failed(seq, 4);
        goto release;
    }
    if (FAILED(IDirect3DSurface9_LockRect(staging, &locked, NULL, D3DLOCK_READONLY))) {
        dump_failed(seq, 5);
        goto release;
    }
    dump_pixels(seq, (uintptr_t)target, desc.Width, desc.Height, (uint32_t)desc.Format,
        locked.Pitch, (const uint8_t *)locked.pBits);
    IDirect3DSurface9_UnlockRect(staging);

release:
    if (staging) IDirect3DSurface9_Release(staging);
    if (resolved) IDirect3DSurface9_Release(resolved);
}

static void dump_target(IDirect3DDevice9 *device, UINT index)
{
    IDirect3DSurface9 *target = NULL;
    D3DSURFACE_DESC desc;
    uint64_t seq;

    if (!dump_accept) {
        return;
    }
    if (FAILED(IDirect3DDevice9_GetRenderTarget(device, index, &target)) || !target) {
        return;
    }
    if (FAILED(IDirect3DSurface9_GetDesc(target, &desc))) {
        IDirect3DSurface9_Release(target);
        return;
    }
    seq = dump_accept((uintptr_t)target, desc.Width, desc.Height, (uint32_t)desc.Format);
    if (seq) {
        read_target(device, target, seq);
    }
    IDirect3DSurface9_Release(target);
}

static void dump_render_targets(IDirect3DDevice9 *device)
{
    UINT count = 1;
    D3DCAPS9 caps;

    if (SUCCEEDED(IDirect3DDevice9_GetDeviceCaps(device, &caps)) && caps.NumSimultaneousRTs > 0) {
        count = caps.NumSimultaneousRTs;
    }
    if (count > 4) count = 4;
    for (UINT index = 0; index < count; ++index) {
        dump_target(device, index);
    }
}

static void observe_bind(IDirect3DDevice9 *device, DWORD index, IDirect3DSurface9 *target)
{
    D3DSURFACE_DESC desc;
    int32_t retain;

    if (!target || !dump_bind) {
        return;
    }
    if (FAILED(IDirect3DSurface9_GetDesc(target, &desc))) {
        return;
    }
    IDirect3DSurface9_AddRef(target);
    retain = dump_bind((uintptr_t)device, (uintptr_t)target, (uint32_t)index,
        desc.Width, desc.Height, (uint32_t)desc.Format);
    if (!retain) {
        IDirect3DSurface9_Release(target);
    }
}

static void read_texture(IDirect3DTexture9 *texture, uint64_t seq)
{
    D3DSURFACE_DESC desc;
    D3DLOCKED_RECT locked;

    if (!dump_pixels || !dump_failed) {
        return;
    }
    if (FAILED(IDirect3DTexture9_GetLevelDesc(texture, 0, &desc)) ||
        desc.Width == 0 || desc.Height == 0) {
        dump_failed(seq, 7);
        return;
    }
    if (FAILED(IDirect3DTexture9_LockRect(texture, 0, &locked, NULL, D3DLOCK_READONLY))) {
        dump_failed(seq, 8);
        return;
    }
    dump_pixels(seq, (uintptr_t)texture, desc.Width, desc.Height, (uint32_t)desc.Format,
        locked.Pitch, (const uint8_t *)locked.pBits);
    IDirect3DTexture9_UnlockRect(texture, 0);
}

static void observe_texture(IDirect3DDevice9 *device, IDirect3DTexture9 *texture)
{
    D3DSURFACE_DESC desc;
    int32_t retain;

    if (!texture || !dump_texture_seen) {
        return;
    }
    if (FAILED(IDirect3DTexture9_GetLevelDesc(texture, 0, &desc))) {
        return;
    }
    IDirect3DTexture9_AddRef(texture);
    retain = dump_texture_seen((uintptr_t)device, (uintptr_t)texture,
        desc.Width, desc.Height, (uint32_t)desc.Format, desc.Usage, (uint32_t)desc.Pool,
        (uint32_t)IDirect3DBaseTexture9_GetLevelCount((IDirect3DBaseTexture9 *)texture));
    if (!retain) {
        IDirect3DTexture9_Release(texture);
    }
}

static void read_render_target_texture(
    IDirect3DDevice9 *device, IDirect3DTexture9 *texture, uint64_t seq,
    const D3DSURFACE_DESC *desc)
{
    IDirect3DSurface9 *level = NULL;
    IDirect3DSurface9 *resolved = NULL;
    IDirect3DSurface9 *staging = NULL;
    D3DLOCKED_RECT locked;

    if (FAILED(IDirect3DTexture9_GetSurfaceLevel(texture, 0, &level))) {
        dump_failed(seq, 9);
        return;
    }
    if (desc->MultiSampleType != D3DMULTISAMPLE_NONE) {
        if (FAILED(IDirect3DDevice9_CreateRenderTarget(device, desc->Width, desc->Height,
                desc->Format, D3DMULTISAMPLE_NONE, 0, FALSE, &resolved, NULL))) {
            dump_failed(seq, 1);
            goto release;
        }
        if (FAILED(IDirect3DDevice9_StretchRect(device, level, NULL, resolved, NULL, D3DTEXF_NONE))) {
            dump_failed(seq, 2);
            goto release;
        }
    }
    if (FAILED(IDirect3DDevice9_CreateOffscreenPlainSurface(device, desc->Width, desc->Height,
            desc->Format, D3DPOOL_SYSTEMMEM, &staging, NULL))) {
        dump_failed(seq, 3);
        goto release;
    }
    if (FAILED(IDirect3DDevice9_GetRenderTargetData(device, resolved ? resolved : level, staging))) {
        dump_failed(seq, 4);
        goto release;
    }
    if (FAILED(IDirect3DSurface9_LockRect(staging, &locked, NULL, D3DLOCK_READONLY))) {
        dump_failed(seq, 5);
        goto release;
    }
    dump_pixels(seq, (uintptr_t)texture, desc->Width, desc->Height, (uint32_t)desc->Format,
        locked.Pitch, (const uint8_t *)locked.pBits);
    IDirect3DSurface9_UnlockRect(staging);

release:
    if (staging) IDirect3DSurface9_Release(staging);
    if (resolved) IDirect3DSurface9_Release(resolved);
    if (level) IDirect3DSurface9_Release(level);
}

static void observe_set_texture(
    IDirect3DDevice9 *device, DWORD sampler, IDirect3DBaseTexture9 *base_texture)
{
    IDirect3DTexture9 *texture;
    D3DSURFACE_DESC desc;
    uint64_t seq;

    if (!base_texture || !dump_set_texture_seen) {
        return;
    }
    if (IDirect3DBaseTexture9_GetType(base_texture) != D3DRTYPE_TEXTURE) {
        return;
    }
    texture = (IDirect3DTexture9 *)base_texture;
    if (FAILED(IDirect3DTexture9_GetLevelDesc(texture, 0, &desc)) ||
        desc.Width == 0 || desc.Height == 0) {
        return;
    }
    seq = dump_set_texture_seen((uintptr_t)device, (uintptr_t)texture, (uint32_t)sampler,
        desc.Width, desc.Height, (uint32_t)desc.Format, desc.Usage, (uint32_t)desc.Pool,
        (uint32_t)IDirect3DBaseTexture9_GetLevelCount(base_texture));
    if (!seq) {
        return;
    }
    if (desc.Usage & D3DUSAGE_RENDERTARGET) {
        read_render_target_texture(device, texture, seq, &desc);
    } else {
        read_texture(texture, seq);
    }
}

/**
 * @summary Read one retained render-target/surface back and deliver its raw pixels to the sink.
 * @details Generic capture primitive: the diagnostic mod calls this through its host control table
 * for a sequence it accepted; the sink receives the locked staging bytes synchronously.
 */
void __cdecl simoder_d3d9_rt_read_surface(uintptr_t device, uintptr_t target, uint64_t seq)
{
    if (!device || !target) {
        if (dump_failed) dump_failed(seq, 6);
        return;
    }
    simoder_in_proxy_call++;
    read_target((IDirect3DDevice9 *)device, (IDirect3DSurface9 *)target, seq);
    simoder_in_proxy_call--;
}

/**
 * @summary Read one retained texture's level 0 back and deliver its raw pixels to the sink.
 */
void __cdecl simoder_d3d9_rt_read_texture(uintptr_t texture, uint64_t seq)
{
    if (!texture) {
        if (dump_failed) dump_failed(seq, 7);
        return;
    }
    simoder_in_proxy_call++;
    read_texture((IDirect3DTexture9 *)texture, seq);
    simoder_in_proxy_call--;
}

/**
 * @summary Release one retained surface the diagnostic mod no longer needs.
 */
void __cdecl simoder_d3d9_rt_release(uintptr_t target)
{
    if (target) {
        IDirect3DSurface9_Release((IDirect3DSurface9 *)target);
    }
}

/**
 * @summary Release one retained texture the diagnostic mod no longer needs.
 */
void __cdecl simoder_d3d9_rt_release_texture(uintptr_t texture)
{
    if (texture) {
        IDirect3DTexture9_Release((IDirect3DTexture9 *)texture);
    }
}

/** @summary Pin the safe-copy bounds the Rust session negotiates at initialization. */
typedef char simoder_rt_draw_copy_bounds[
    (RT_DRAW_PREFIX_BYTES <= RT_DRAW_MAX_SHADER_COPY_BYTES
     && RT_DRAW_MAX_SHADER_COPY_BYTES <= 65536u) ? 1 : -1];
#define RT_DRAW_SAMPLERS 16
#define RT_DRAW_FLAG_GET_TEXTURE_FAILED 1u
#define RT_DRAW_KIND_PRIMITIVE 0u
#define RT_DRAW_KIND_INDEXED 1u

typedef struct {
    uintptr_t texture;
    uint32_t width;
    uint32_t height;
    uint32_t format;
} rt_draw_sampler;

typedef struct {
    uintptr_t render_target;
    uintptr_t vertex_shader;
    uintptr_t pixel_shader;
    uint32_t kind;
    uint32_t primitive_count;
    uint32_t vertex_count;
    uint32_t render_target_width;
    uint32_t render_target_height;
    uint32_t render_target_format;
    uint32_t viewport_width;
    uint32_t viewport_height;
    uint32_t vertex_shader_bytes;
    uint32_t pixel_shader_bytes;
    uint32_t vertex_shader_prefix_length;
    uint32_t pixel_shader_prefix_length;
    const uint8_t *vertex_shader_prefix;
    const uint8_t *pixel_shader_prefix;
    uint32_t flags;
    uint32_t sampler_mask;
    rt_draw_sampler samplers[RT_DRAW_SAMPLERS];
} rt_draw_record;

typedef char simoder_rt_draw_record_size[
    (sizeof(rt_draw_record) == ((sizeof(void *) == 4) ? 332u : 480u)) ? 1 : -1];

typedef int32_t (__cdecl *rt_draw_frame)(uintptr_t device);
typedef int32_t (__cdecl *rt_draw_sink)(const rt_draw_record *record);

static rt_draw_frame draw_frame_observe;
static rt_draw_sink draw_record_sink;
static int32_t draw_layout_ok;
static int32_t draw_capture_active;
static int32_t draw_capture_done;

/**
 * @summary Safely copy at most `capacity` leading bytes of one vertex shader without overflowing
 * `buffer`.
 * @details D3D9 `GetFunction(pData, &size)` always writes the entire shader bytecode (`size` bytes)
 * into `pData` regardless of `*pSizeOfData`'s input value. When `size > capacity`, allocate a
 * bounded temporary buffer up to `RT_DRAW_MAX_SHADER_COPY_BYTES` so stack buffers are never overrun.
 */
static uint32_t copy_vertex_shader_prefix(
    IDirect3DVertexShader9 *shader, uint8_t *buffer, uint32_t capacity, uint32_t *total)
{
    UINT size = 0;
    UINT copy;
    uint8_t *scratch;

    *total = 0;
    if (!shader || FAILED(IDirect3DVertexShader9_GetFunction(shader, NULL, &size)) || size == 0) {
        return 0;
    }
    *total = (uint32_t)size;
    if (size <= capacity) {
        copy = size;
        if (FAILED(IDirect3DVertexShader9_GetFunction(shader, buffer, &copy))) {
            return 0;
        }
        return (uint32_t)copy;
    }
    if (size > RT_DRAW_MAX_SHADER_COPY_BYTES) {
        return 0;
    }
    scratch = (uint8_t *)malloc(size);
    if (!scratch) {
        return 0;
    }
    copy = size;
    if (FAILED(IDirect3DVertexShader9_GetFunction(shader, scratch, &copy))) {
        free(scratch);
        return 0;
    }
    if (copy > capacity) copy = capacity;
    memcpy(buffer, scratch, copy);
    free(scratch);
    return (uint32_t)copy;
}

/**
 * @summary Safely copy at most `capacity` leading bytes of one pixel shader without overflowing
 * `buffer`.
 */
static uint32_t copy_pixel_shader_prefix(
    IDirect3DPixelShader9 *shader, uint8_t *buffer, uint32_t capacity, uint32_t *total)
{
    UINT size = 0;
    UINT copy;
    uint8_t *scratch;

    *total = 0;
    if (!shader || FAILED(IDirect3DPixelShader9_GetFunction(shader, NULL, &size)) || size == 0) {
        return 0;
    }
    *total = (uint32_t)size;
    if (size <= capacity) {
        copy = size;
        if (FAILED(IDirect3DPixelShader9_GetFunction(shader, buffer, &copy))) {
            return 0;
        }
        return (uint32_t)copy;
    }
    if (size > RT_DRAW_MAX_SHADER_COPY_BYTES) {
        return 0;
    }
    scratch = (uint8_t *)malloc(size);
    if (!scratch) {
        return 0;
    }
    copy = size;
    if (FAILED(IDirect3DPixelShader9_GetFunction(shader, scratch, &copy))) {
        free(scratch);
        return 0;
    }
    if (copy > capacity) copy = capacity;
    memcpy(buffer, scratch, copy);
    free(scratch);
    return (uint32_t)copy;
}

static void capture_draw(
    IDirect3DDevice9 *device, uint32_t kind, uint32_t primitive_count, uint32_t vertex_count)
{
    rt_draw_record record;
    IDirect3DSurface9 *target = NULL;
    IDirect3DVertexShader9 *vertex_shader = NULL;
    IDirect3DPixelShader9 *pixel_shader = NULL;
    D3DSURFACE_DESC desc;
    D3DVIEWPORT9 viewport;
    uint8_t vertex_prefix[RT_DRAW_PREFIX_BYTES];
    uint8_t pixel_prefix[RT_DRAW_PREFIX_BYTES];
    uint32_t sampler;

    memset(&record, 0, sizeof record);
    record.kind = kind;
    record.primitive_count = primitive_count;
    record.vertex_count = vertex_count;

    if (SUCCEEDED(IDirect3DDevice9_GetRenderTarget(device, 0, &target)) && target) {
        if (SUCCEEDED(IDirect3DSurface9_GetDesc(target, &desc))) {
            record.render_target = (uintptr_t)target;
            record.render_target_width = desc.Width;
            record.render_target_height = desc.Height;
            record.render_target_format = (uint32_t)desc.Format;
        }
        IDirect3DSurface9_Release(target);
    }
    if (SUCCEEDED(IDirect3DDevice9_GetViewport(device, &viewport))) {
        record.viewport_width = viewport.Width;
        record.viewport_height = viewport.Height;
    }
    if (SUCCEEDED(IDirect3DDevice9_GetVertexShader(device, &vertex_shader)) && vertex_shader) {
        record.vertex_shader = (uintptr_t)vertex_shader;
        record.vertex_shader_prefix_length = copy_vertex_shader_prefix(vertex_shader, vertex_prefix,
            (uint32_t)sizeof vertex_prefix, &record.vertex_shader_bytes);
        record.vertex_shader_prefix = vertex_prefix;
    }
    if (SUCCEEDED(IDirect3DDevice9_GetPixelShader(device, &pixel_shader)) && pixel_shader) {
        record.pixel_shader = (uintptr_t)pixel_shader;
        record.pixel_shader_prefix_length = copy_pixel_shader_prefix(pixel_shader, pixel_prefix,
            (uint32_t)sizeof pixel_prefix, &record.pixel_shader_bytes);
        record.pixel_shader_prefix = pixel_prefix;
    }
    for (sampler = 0; sampler < (uint32_t)RT_DRAW_SAMPLERS; ++sampler) {
        IDirect3DBaseTexture9 *texture = NULL;
        if (FAILED(IDirect3DDevice9_GetTexture(device, sampler, &texture))) {
            record.flags |= RT_DRAW_FLAG_GET_TEXTURE_FAILED;
            continue;
        }
        if (!texture) continue;
        if (IDirect3DBaseTexture9_GetType(texture) == D3DRTYPE_TEXTURE &&
            SUCCEEDED(IDirect3DTexture9_GetLevelDesc((IDirect3DTexture9 *)texture, 0, &desc))) {
            record.samplers[sampler].texture = (uintptr_t)texture;
            record.samplers[sampler].width = desc.Width;
            record.samplers[sampler].height = desc.Height;
            record.samplers[sampler].format = (uint32_t)desc.Format;
            record.sampler_mask |= ((uint32_t)1 << sampler);
        }
        IDirect3DBaseTexture9_Release(texture);
    }
    if (draw_record_sink && draw_record_sink(&record) < 0) {
        draw_capture_done = 1;
    }
    if (pixel_shader) IDirect3DPixelShader9_Release(pixel_shader);
    if (vertex_shader) IDirect3DVertexShader9_Release(vertex_shader);
}

/* ============================================================================================
 * Production D3D9 COM method wrappers
 * ============================================================================================ */

/**
 * @summary Forward one failed D3D9 call's HRESULT to the sole Rust observer.
 * @details Observation only: the proxy has already computed the original return value, this only
 * forwards bounded scalar arguments to Rust; `SUCCEEDED` results and a missing callback do nothing.
 * No COM call, allocation or return-value change happens here. `pool` carries the create-kind
 * argument (`D3DPOOL` for textures, `Lockable` for render targets; `0` elsewhere).
 */
static void notify_dx_failure(
    IDirect3DDevice9 *device, HRESULT hr, uint32_t stage, uint32_t width, uint32_t height,
    uint32_t format, uint32_t pool)
{
    /* Only game-facing calls are reported: Simoder's own internal readback/observer COM calls run
       with `simoder_in_proxy_call > 0` and must never surface as a city-load DX failure. */
    if (simoder_in_proxy_call == 0 && proxy_cb.on_dx_failure && FAILED(hr)) {
        proxy_cb.on_dx_failure(
            (uintptr_t)device, (int32_t)hr, stage, width, height, format, pool);
    }
}

/**
 * @summary Report one successfully created shader handle to Rust (`renderer_bridge` ledger).
 * @details Runs on the D3D9 render thread inside the thread-local re-entrancy guard; the callback
 * only records the handle identity and never calls back into D3D9. `origin` is `FUNCTION`,
 * `BASELINE` or `OVERRIDE`; `override_hr` is the failed override HRESULT when a bridge override was
 * attempted and rejected, `0` otherwise.
 */
static void notify_shader_created(
    IDirect3DDevice9 *device, uint32_t stage, uintptr_t handle, uint32_t origin,
    int32_t override_hr, int32_t is_shadow)
{
    if (handle == 0) return;
    /* Phase C: a newly created handle may reuse a released address; drop stale alias/shadow entries
       and record a new shadow-VS handle before Rust observes the creation. */
    note_created_shader(stage, handle, is_shadow);
    if (!proxy_cb.on_shader_created) return;
    simoder_in_proxy_call++;
    proxy_cb.on_shader_created(
        (uintptr_t)device, stage, handle, origin, override_hr, is_shadow);
    simoder_in_proxy_call--;
}

/**
 * @summary Drop the cached shadow-VS COM handle list after a device Reset or a new device creation.
 * @details A new device owns new shader handles; on the same device D3D9 `Reset` preserves shader
 * objects, so clearing here is conservative (the list is reconstructed
 * lazily by `bound_vertex_shader_is_shadow`). The clear guards against a reused handle address
 * aliasing a non-shadow shader into a spurious identity override or matching a stale ledger
 * after device-lost recovery.
 */
static void reset_shadow_shader_ledgers(void)
{
    current_vertex_shader = NULL;
    current_vertex_shader_is_shadow = 0;
    shadow_vertex_shader_count = 0;
    shadow_identity_last = NULL;
    shadow_checked_handle = NULL;
    shadow_checked_is_shadow = 0;
}

static HRESULT STDMETHODCALLTYPE proxy_reset(
    IDirect3DDevice9 *device, D3DPRESENT_PARAMETERS *params)
{
    reset_proc original = (reset_proc)dispatch_slot(0, 0, SLOT_RESET);
    HRESULT result;
    if (!original) return D3DERR_INVALIDCALL;

    if (simoder_in_proxy_call == 0 && proxy_cb.on_reset_before) {
        simoder_in_proxy_call++;
        proxy_cb.on_reset_before((uintptr_t)device);
        simoder_in_proxy_call--;
    }
    result = original(device, params);
    if (simoder_in_proxy_call == 0) {
        /* Reset drops device state and D3DPOOL_DEFAULT resources but keeps shader objects alive
           (the game does not recreate shaders after its startup Reset). Shadow-VS handles are
           cleared conservatively; shader aliases and the Rust handle ledger must survive
           so a Present-boundary swap after Reset can still alias live game handles. */
        reset_shadow_shader_ledgers();
    }
    if (simoder_in_proxy_call == 0 && proxy_cb.on_reset_after) {
        simoder_in_proxy_call++;
        proxy_cb.on_reset_after((uintptr_t)device, (int32_t)result);
        simoder_in_proxy_call--;
    }
    notify_dx_failure(device, result, DX_STAGE_RESET, 0, 0, 0, 0);
    return result;
}

static HRESULT STDMETHODCALLTYPE proxy_present(
    IDirect3DDevice9 *device, const RECT *source, const RECT *destination,
    HWND override_window, const RGNDATA *dirty)
{
    present_proc original = (present_proc)dispatch_slot(0, 0, SLOT_PRESENT);
    uint64_t request = 0;
    HRESULT result;
    if (!original) return D3DERR_INVALIDCALL;

    if (simoder_in_proxy_call == 0 && proxy_cb.on_present_before) {
        simoder_in_proxy_call++;
        proxy_cb.on_present_before((uintptr_t)device);
        simoder_in_proxy_call--;
    }
    /* Phase C: a pending generation was committed by `on_present_before`; rebind any currently
       bound VS/PS through the alias table so a state-block replay or cached handle becomes visible
       without waiting for a new Create*Shader. No-op until an alias exists. */
    if (simoder_in_proxy_call == 0 && shader_alias_count > 0) {
        translate_bound_shaders(device);
    }

    if (simoder_capture_armed && simoder_in_proxy_call == 0) {
        simoder_in_proxy_call++;
        if (draw_layout_ok && draw_frame_observe) {
            draw_capture_active = draw_frame_observe((uintptr_t)device);
        }
        if (dump_interest && dump_interest((uintptr_t)device)) {
            dump_render_targets(device);
        }
        simoder_in_proxy_call--;
    }

    if (simoder_in_proxy_call == 0 && want_frame && want_frame() && !source && !destination) {
        IDirect3DSwapChain9 *swap = NULL;
        simoder_in_proxy_call++;
        if (SUCCEEDED(IDirect3DDevice9_GetSwapChain(device, 0, &swap))) {
            D3DPRESENT_PARAMETERS params;
            if (SUCCEEDED(IDirect3DSwapChain9_GetPresentParameters(swap, &params)) && params.Windowed) {
                HWND window = override_window ? override_window : params.hDeviceWindow;
                if (!window) {
                    D3DDEVICE_CREATION_PARAMETERS creation;
                    if (SUCCEEDED(IDirect3DDevice9_GetCreationParameters(device, &creation))) {
                        window = creation.hFocusWindow;
                    }
                }
                if (window && claim_frame) {
                    int32_t copy_pixels = 0;
                    request = claim_frame((uintptr_t)window, &copy_pixels);
                    if (request && copy_pixels && send_frame) {
                        read_back(request, device, swap, send_frame);
                    }
                }
            }
            IDirect3DSwapChain9_Release(swap);
        }
        simoder_in_proxy_call--;
    }

    result = original(device, source, destination, override_window, dirty);
    notify_dx_failure(device, result, DX_STAGE_PRESENT, 0, 0, 0, 0);

    if (request && finish_frame) {
        finish_frame(request, SUCCEEDED(result));
    }
    return result;
}

static HRESULT STDMETHODCALLTYPE proxy_create_texture(
    IDirect3DDevice9 *device, UINT width, UINT height, UINT levels, DWORD usage,
    D3DFORMAT format, D3DPOOL pool, IDirect3DTexture9 **texture, HANDLE *shared_handle)
{
    create_texture_proc original = (create_texture_proc)dispatch_slot(0, 0, SLOT_CREATE_TEXTURE);
    HRESULT result;
    if (!original) return D3DERR_INVALIDCALL;

    result = original(device, width, height, levels, usage, format, pool, texture, shared_handle);
    notify_dx_failure(
        device, result, DX_STAGE_CREATE_TEXTURE, (uint32_t)width, (uint32_t)height,
        (uint32_t)format, (uint32_t)pool);
    if (simoder_in_proxy_call == 0 && SUCCEEDED(result) && texture && *texture) {
        simoder_in_proxy_call++;
        if (proxy_cb.on_create_texture) {
            proxy_cb.on_create_texture(
                (uintptr_t)device, (uintptr_t)*texture, (uint32_t)width, (uint32_t)height,
                (uint32_t)levels, (uint32_t)usage, (uint32_t)format, (uint32_t)pool);
        }
        if (simoder_capture_armed) {
            observe_texture(device, *texture);
        }
        simoder_in_proxy_call--;
    }
    return result;
}

static HRESULT STDMETHODCALLTYPE proxy_create_render_target(
    IDirect3DDevice9 *device, UINT width, UINT height, D3DFORMAT format,
    D3DMULTISAMPLE_TYPE multisample, DWORD multisample_quality, BOOL lockable,
    IDirect3DSurface9 **surface, HANDLE *shared_handle)
{
    create_render_target_proc original =
        (create_render_target_proc)dispatch_slot(0, 0, SLOT_CREATE_RENDER_TARGET);
    HRESULT result;
    if (!original) return D3DERR_INVALIDCALL;

    result = original(device, width, height, format, multisample, multisample_quality, lockable,
        surface, shared_handle);
    /* `pool` carries `Lockable` (0/1) for this create kind: bounded and useful for OOM triage. */
    notify_dx_failure(
        device, result, DX_STAGE_CREATE_RENDER_TARGET, (uint32_t)width, (uint32_t)height,
        (uint32_t)format, (uint32_t)lockable);
    return result;
}

static HRESULT STDMETHODCALLTYPE proxy_set_render_target(
    IDirect3DDevice9 *device, DWORD index, IDirect3DSurface9 *target)
{
    set_render_target_proc original =
        (set_render_target_proc)dispatch_slot(0, 0, SLOT_SET_RENDER_TARGET);
    HRESULT result;
    if (!original) return D3DERR_INVALIDCALL;

    result = original(device, index, target);
    if (simoder_in_proxy_call == 0 && SUCCEEDED(result)) {
        simoder_in_proxy_call++;
        if (proxy_cb.on_set_render_target) {
            proxy_cb.on_set_render_target((uintptr_t)device, (uint32_t)index, (uintptr_t)target);
        }
        if (simoder_capture_armed) {
            observe_bind(device, index, target);
        }
        simoder_in_proxy_call--;
    }
    return result;
}

static HRESULT STDMETHODCALLTYPE proxy_clear(
    IDirect3DDevice9 *device, DWORD count, const D3DRECT *rects, DWORD flags,
    D3DCOLOR color, float z, DWORD stencil)
{
    clear_proc original = (clear_proc)dispatch_slot(0, 0, SLOT_CLEAR);
    HRESULT result;
    if (!original) return D3DERR_INVALIDCALL;

    result = original(device, count, rects, flags, color, z, stencil);
    if (simoder_in_proxy_call == 0 && SUCCEEDED(result) && proxy_cb.on_clear) {
        simoder_in_proxy_call++;
        proxy_cb.on_clear((uintptr_t)device, (uint32_t)count, (uint32_t)flags);
        simoder_in_proxy_call--;
    }
    return result;
}

static HRESULT STDMETHODCALLTYPE proxy_set_viewport(
    IDirect3DDevice9 *device, const D3DVIEWPORT9 *viewport)
{
    set_viewport_proc original = (set_viewport_proc)dispatch_slot(0, 0, SLOT_SET_VIEWPORT);
    HRESULT result;
    if (!original) return D3DERR_INVALIDCALL;

    result = original(device, viewport);
    if (simoder_in_proxy_call == 0 && SUCCEEDED(result) && viewport && proxy_cb.on_set_viewport) {
        simoder_in_proxy_call++;
        proxy_cb.on_set_viewport(
            (uintptr_t)device, viewport->X, viewport->Y, viewport->Width, viewport->Height);
        simoder_in_proxy_call--;
    }
    return result;
}

static HRESULT STDMETHODCALLTYPE proxy_set_texture(
    IDirect3DDevice9 *device, DWORD sampler, IDirect3DBaseTexture9 *texture)
{
    set_texture_proc original = (set_texture_proc)dispatch_slot(0, 0, SLOT_SET_TEXTURE);
    HRESULT result;
    if (!original) return D3DERR_INVALIDCALL;

    result = original(device, sampler, texture);
    if (simoder_in_proxy_call == 0 && SUCCEEDED(result)) {
        simoder_in_proxy_call++;
        if (proxy_cb.on_set_texture) {
            proxy_cb.on_set_texture((uintptr_t)device, (uint32_t)sampler, (uintptr_t)texture);
        }
        if (simoder_capture_armed) {
            observe_set_texture(device, sampler, texture);
        }
        simoder_in_proxy_call--;
    }
    return result;
}

static int32_t shader_bytes_contain_shadow_name(const unsigned char *bytes, size_t len)
{
    static const char name[] = "shadowFrustumInfo";
    size_t i;
    if (!bytes || len < sizeof(name) - 1u) return 0;
    for (i = 0; i + (sizeof(name) - 1u) <= len; ++i) {
        if (memcmp(bytes + i, name, sizeof(name) - 1u) == 0) return 1;
    }
    return 0;
}

/* Identify the bound VS by its own token stream so a recreated/recompiled shadow VS is caught even
   when the CreateVertexShader handle is not in the C shadow list (new device or conservative Reset
   clear). Cached per handle because GetFunction is only called when the bound shader changes. */
static int32_t bound_vertex_shader_is_shadow(IDirect3DVertexShader9 *bound)
{
    UINT size = 0;
    static unsigned char buffer[65536];
    if (!bound) return 0;
    if (bound == shadow_checked_handle) {
        return shadow_checked_is_shadow;
    }
    shadow_checked_handle = bound;
    shadow_checked_is_shadow = is_shadow_vertex_shader(bound);
    if (!shadow_checked_is_shadow) {
        if (SUCCEEDED(IDirect3DVertexShader9_GetFunction(bound, NULL, &size)) && size > 0 &&
            size <= (UINT)sizeof(buffer) &&
            SUCCEEDED(IDirect3DVertexShader9_GetFunction(bound, buffer, &size))) {
            shadow_checked_is_shadow = shader_bytes_contain_shadow_name(buffer, (size_t)size);
        }
    }
    return shadow_checked_is_shadow;
}

static void ensure_shadow_identity(IDirect3DDevice9 *device)
{
    IDirect3DVertexShader9 *bound = current_vertex_shader;
    int32_t shadow = current_vertex_shader_is_shadow;
    if (!shadow_capture_active) return;
    if (!bound) {
        /* State blocks or external callers can bind outside the proxy; only then query the device. */
        if (FAILED(IDirect3DDevice9_GetVertexShader(device, &bound)) || !bound) return;
        shadow = bound_vertex_shader_is_shadow(bound);
    }
    if (!shadow) return;
    if (shadow_identity_last == bound) return;
    {
        static const float identity[4] = { 1.0f, 1.0f, 1.0f, 1.0f };
        set_vs_const_f_proc set_const =
            (set_vs_const_f_proc)dispatch_slot(0, 0, SLOT_SET_VS_CONST_F);
        if (set_const) {
            set_const(device, 0, identity, 1);
            shadow_identity_last = bound;
            if (proxy_cb.on_shadow_override) {
                proxy_cb.on_shadow_override((uintptr_t)device);
            }
        }
    }
}

static HRESULT STDMETHODCALLTYPE proxy_draw_primitive(
    IDirect3DDevice9 *device, D3DPRIMITIVETYPE type, UINT start_vertex, UINT primitive_count)
{
    draw_primitive_proc original = (draw_primitive_proc)dispatch_slot(0, 0, SLOT_DRAW_PRIMITIVE);
    HRESULT result;
    if (!original) return D3DERR_INVALIDCALL;

    if (simoder_in_proxy_call == 0) {
        ensure_shadow_identity(device);
    }
    if (simoder_in_proxy_call == 0 && proxy_cb.on_draw_primitive) {
        int32_t handled;
        simoder_in_proxy_call++;
        handled = proxy_cb.on_draw_primitive(
            (uintptr_t)device, (uint32_t)type, (uint32_t)start_vertex,
            (uint32_t)primitive_count, 0, 0, 0, 0);
        simoder_in_proxy_call--;
        if (handled) {
            return D3D_OK;
        }
    }
    result = original(device, type, start_vertex, primitive_count);
    if (simoder_capture_armed && simoder_in_proxy_call == 0 && SUCCEEDED(result) &&
        draw_layout_ok && draw_capture_active && !draw_capture_done) {
        simoder_in_proxy_call++;
        capture_draw(device, RT_DRAW_KIND_PRIMITIVE, (uint32_t)primitive_count, 0);
        simoder_in_proxy_call--;
    }
    return result;
}

static HRESULT STDMETHODCALLTYPE proxy_draw_indexed_primitive(
    IDirect3DDevice9 *device, D3DPRIMITIVETYPE type, INT base_vertex_index,
    UINT min_vertex_index, UINT num_vertices, UINT start_index, UINT primitive_count)
{
    draw_indexed_primitive_proc original =
        (draw_indexed_primitive_proc)dispatch_slot(0, 0, SLOT_DRAW_INDEXED_PRIMITIVE);
    HRESULT result;
    if (!original) return D3DERR_INVALIDCALL;

    if (simoder_in_proxy_call == 0) {
        ensure_shadow_identity(device);
    }
    if (simoder_in_proxy_call == 0 && proxy_cb.on_draw_indexed_primitive) {
        int32_t handled;
        simoder_in_proxy_call++;
        handled = proxy_cb.on_draw_indexed_primitive(
            (uintptr_t)device, (uint32_t)type, (uint32_t)base_vertex_index,
            (uint32_t)min_vertex_index, (uint32_t)num_vertices,
            (uint32_t)start_index, (uint32_t)primitive_count, 0);
        simoder_in_proxy_call--;
        if (handled) {
            return D3D_OK;
        }
    }
    result = original(device, type, base_vertex_index, min_vertex_index, num_vertices,
        start_index, primitive_count);
    if (simoder_capture_armed && simoder_in_proxy_call == 0 && SUCCEEDED(result) &&
        draw_layout_ok && draw_capture_active && !draw_capture_done) {
        simoder_in_proxy_call++;
        capture_draw(device, RT_DRAW_KIND_INDEXED, (uint32_t)primitive_count, (uint32_t)num_vertices);
        simoder_in_proxy_call--;
    }
    return result;
}

static HRESULT STDMETHODCALLTYPE proxy_set_vertex_shader(
    IDirect3DDevice9 *device, IDirect3DVertexShader9 *shader)
{
    set_vertex_shader_proc original =
        (set_vertex_shader_proc)dispatch_slot(0, 0, SLOT_SET_VERTEX_SHADER);
    if (!original) return D3DERR_INVALIDCALL;

    if (simoder_in_proxy_call == 0) {
        uintptr_t translated = translate_shader_handle(SIMODER_SHADER_STAGE_VS, (uintptr_t)shader);
        IDirect3DVertexShader9 *target = (IDirect3DVertexShader9 *)translated;
        int32_t shadow = is_shadow_vertex_shader(shader) || is_shadow_vertex_shader(target);
        current_vertex_shader = target;
        current_vertex_shader_is_shadow = shadow;
        if (shadow && target) {
            record_shadow_vertex_shader(target);
        }
        return original(device, target);
    }
    return original(device, shader);
}

/**
 * @summary Translate live aliases for `SetPixelShader` so game-held/pixel-state-block handles bind
 * the swapped program (Phase C).
 */
static HRESULT STDMETHODCALLTYPE proxy_set_pixel_shader(
    IDirect3DDevice9 *device, IDirect3DPixelShader9 *shader)
{
    set_pixel_shader_proc original =
        (set_pixel_shader_proc)dispatch_slot(0, 0, SLOT_SET_PIXEL_SHADER);
    if (!original) return D3DERR_INVALIDCALL;

    if (simoder_in_proxy_call == 0) {
        uintptr_t translated = translate_shader_handle(SIMODER_SHADER_STAGE_PS, (uintptr_t)shader);
        return original(device, (IDirect3DPixelShader9 *)translated);
    }
    return original(device, shader);
}

static HRESULT STDMETHODCALLTYPE proxy_create_vertex_shader(
    IDirect3DDevice9 *device, const DWORD *function, IDirect3DVertexShader9 **shader)
{
    create_vertex_shader_proc original =
        (create_vertex_shader_proc)dispatch_slot(0, 0, SLOT_CREATE_VERTEX_SHADER);
    HRESULT hr = D3DERR_INVALIDCALL;
    int32_t is_shadow = 0;
    int32_t override_hr = 0;
    int32_t replaced = 0;
    if (!original) return D3DERR_INVALIDCALL;

    /* A nested Create*Shader (driver/observer re-entry) must not touch the Rust selection TLS,
       shadow/alias ledgers or creation callback: forward it without notification. The top-level
       call holds simoder_in_proxy_call across every original attempt, including the final
       function fallback, so single-slot LAST_SHADER_PROGRAM cannot be overwritten before
       notify_shader_created consumes it. */
    if (simoder_in_proxy_call != 0) {
        if (shader) *shader = NULL;
        return original(device, function, shader);
    }
    simoder_in_proxy_call++;
    if (function && proxy_cb.on_create_vertex_shader) {
        simoder_shader_selection selection;
        memset(&selection, 0, sizeof(selection));
        replaced = proxy_cb.on_create_vertex_shader(
            (uintptr_t)device, (const uint32_t *)function, &selection);
        is_shadow = selection.is_shadow;
        if (replaced) {
            if (selection.override_bytes && selection.override_len > 0) {
                if (shader) *shader = NULL;
                hr = original(device, (const DWORD *)selection.override_bytes, shader);
                override_hr = hr;
                if (SUCCEEDED(hr)) {
                    if (shader && *shader) {
                        notify_shader_created(
                            device, SIMODER_SHADER_STAGE_VS, (uintptr_t)*shader,
                            SIMODER_SHADER_ORIGIN_OVERRIDE, 0, is_shadow);
                    }
                    simoder_in_proxy_call--;
                    return hr;
                }
            }
            if (selection.baseline && selection.baseline_len > 0) {
                if (shader) *shader = NULL;
                hr = original(device, (const DWORD *)selection.baseline, shader);
                if (SUCCEEDED(hr)) {
                    if (shader && *shader) {
                        notify_shader_created(
                            device, SIMODER_SHADER_STAGE_VS, (uintptr_t)*shader,
                            SIMODER_SHADER_ORIGIN_BASELINE, override_hr, is_shadow);
                    }
                    simoder_in_proxy_call--;
                    return hr;
                }
            }
        }
    }
    if (shader) *shader = NULL;
    hr = original(device, function, shader);
    if (SUCCEEDED(hr) && shader && *shader) {
        notify_shader_created(
            device, SIMODER_SHADER_STAGE_VS, (uintptr_t)*shader,
            SIMODER_SHADER_ORIGIN_FUNCTION, override_hr, is_shadow);
    }
    simoder_in_proxy_call--;
    if (FAILED(hr)) {
        notify_dx_failure(device, hr, DX_STAGE_CREATE_SHADER, 0, 0, 0, 0);
    }
    return hr;
}

static HRESULT STDMETHODCALLTYPE proxy_create_pixel_shader(
    IDirect3DDevice9 *device, const DWORD *function, IDirect3DPixelShader9 **shader)
{
    create_pixel_shader_proc original =
        (create_pixel_shader_proc)dispatch_slot(0, 0, SLOT_CREATE_PIXEL_SHADER);
    HRESULT hr = D3DERR_INVALIDCALL;
    int32_t override_hr = 0;
    int32_t replaced = 0;
    if (!original) return D3DERR_INVALIDCALL;

    /* Nested create: never touch Rust selection TLS/ledger or notify. */
    if (simoder_in_proxy_call != 0) {
        if (shader) *shader = NULL;
        return original(device, function, shader);
    }
    simoder_in_proxy_call++;
    if (function && proxy_cb.on_create_pixel_shader) {
        simoder_shader_selection selection;
        memset(&selection, 0, sizeof(selection));
        replaced = proxy_cb.on_create_pixel_shader(
            (uintptr_t)device, (const uint32_t *)function, &selection);
        if (replaced) {
            if (selection.override_bytes && selection.override_len > 0) {
                if (shader) *shader = NULL;
                hr = original(device, (const DWORD *)selection.override_bytes, shader);
                override_hr = hr;
                if (SUCCEEDED(hr)) {
                    if (shader && *shader) {
                        notify_shader_created(
                            device, SIMODER_SHADER_STAGE_PS, (uintptr_t)*shader,
                            SIMODER_SHADER_ORIGIN_OVERRIDE, 0, 0);
                    }
                    simoder_in_proxy_call--;
                    return hr;
                }
            }
            if (selection.baseline && selection.baseline_len > 0) {
                if (shader) *shader = NULL;
                hr = original(device, (const DWORD *)selection.baseline, shader);
                if (SUCCEEDED(hr)) {
                    if (shader && *shader) {
                        notify_shader_created(
                            device, SIMODER_SHADER_STAGE_PS, (uintptr_t)*shader,
                            SIMODER_SHADER_ORIGIN_BASELINE, override_hr, 0);
                    }
                    simoder_in_proxy_call--;
                    return hr;
                }
            }
        }
    }
    if (shader) *shader = NULL;
    hr = original(device, function, shader);
    if (SUCCEEDED(hr) && shader && *shader) {
        notify_shader_created(
            device, SIMODER_SHADER_STAGE_PS, (uintptr_t)*shader,
            SIMODER_SHADER_ORIGIN_FUNCTION, override_hr, 0);
    }
    simoder_in_proxy_call--;
    if (FAILED(hr)) {
        notify_dx_failure(device, hr, DX_STAGE_CREATE_SHADER, 0, 0, 0, 0);
    }
    return hr;
}

/**
 * @summary Whether `shader` is one of the recorded `shadowFrustumInfo` VS handles.
 */
static int32_t is_shadow_vertex_shader(IDirect3DVertexShader9 *shader)
{
    int32_t i;
    if (!shader) return 0;
    for (i = 0; i < shadow_vertex_shader_count; ++i) {
        if (shadow_vertex_shaders[i] == shader) return 1;
    }
    return 0;
}

/**
 * @summary Record a `CreateVertexShader` handle as a `shadowFrustumInfo` VS (deduplicated, bounded).
 * @details When the fixed 8-entry ledger is full, replace an entry that is neither the currently
 * bound VS nor the new handle; live swaps therefore retain the active shadow handle and at most a
 * few historical ones. `promote_shadow_alias` removes superseded sources so repeated hot swaps do
 * not exhaust the ledger.
 */
static void record_shadow_vertex_shader(IDirect3DVertexShader9 *shader)
{
    int32_t i, evict = -1;
    if (!shader) return;
    for (i = 0; i < shadow_vertex_shader_count; ++i) {
        if (shadow_vertex_shaders[i] == shader) return;
    }
    shadow_checked_handle = NULL;
    if (shadow_vertex_shader_count < (int32_t)SHADOW_FRUSTUM_VS_MAX_HANDLES) {
        shadow_vertex_shaders[shadow_vertex_shader_count++] = shader;
        return;
    }
    for (i = 0; i < shadow_vertex_shader_count; ++i) {
        if (shadow_vertex_shaders[i] != current_vertex_shader && shadow_vertex_shaders[i] != shader) {
            evict = i;
            break;
        }
    }
    if (evict < 0) evict = 0;
    shadow_vertex_shaders[evict] = shader;
}

/**
 * @summary Remove one handle from the shadow-VS ledger (swap promotion, release, or address reuse).
 */
static void remove_shadow_vertex_shader(IDirect3DVertexShader9 *shader)
{
    int32_t i;
    if (!shader) return;
    for (i = 0; i < shadow_vertex_shader_count; ++i) {
        if (shadow_vertex_shaders[i] == shader) {
            shadow_vertex_shaders[i] = shadow_vertex_shaders[shadow_vertex_shader_count - 1];
            shadow_vertex_shaders[shadow_vertex_shader_count - 1] = NULL;
            shadow_vertex_shader_count--;
            shadow_checked_handle = NULL;
            return;
        }
    }
}

/**
 * @summary Hash one `(stage, from)` pair into the fixed alias lookup index.
 */
static uint32_t shader_alias_hash_slot(uint32_t stage, uintptr_t from)
{
    uint64_t value = (uint64_t)from;
    uint32_t mixed = (uint32_t)value ^ (uint32_t)(value >> 32);
    mixed ^= stage * 0x9E3779B9u;
    mixed ^= mixed >> 16;
    mixed *= 0x85EBCA6Bu;
    mixed ^= mixed >> 13;
    return mixed & (SIMODER_SHADER_ALIAS_HASH_SIZE - 1u);
}

/**
 * @summary Rebuild the fixed open-addressed alias index from the live table.
 * @details The first entry wins for duplicate `(stage, from)` keys, matching the previous linear
 * scan; the index holds 1-based table positions so zero-initialised storage means empty.
 */
static void shader_alias_hash_rebuild(void)
{
    uint32_t i;
    memset(shader_alias_hash, 0, sizeof(shader_alias_hash));
    for (i = 0; i < shader_alias_count; ++i) {
        uint32_t slot = shader_alias_hash_slot(shader_aliases[i].stage, shader_aliases[i].from);
        for (;;) {
            uint16_t entry = shader_alias_hash[slot];
            uint32_t existing;
            if (entry == 0) {
                shader_alias_hash[slot] = (uint16_t)(i + 1u);
                break;
            }
            existing = (uint32_t)entry - 1u;
            if (shader_aliases[existing].stage == shader_aliases[i].stage &&
                shader_aliases[existing].from == shader_aliases[i].from) {
                break;
            }
            slot = (slot + 1u) & (SIMODER_SHADER_ALIAS_HASH_SIZE - 1u);
        }
    }
    shader_alias_hash_valid = 1;
}

/**
 * @summary Look up one live alias target in O(1) expected time.
 * @return 1 and the target in `*out` when found; 0 when `(stage, from)` is absent.
 */
static int32_t shader_alias_lookup(uint32_t stage, uintptr_t from, uintptr_t *out)
{
    uint32_t slot;
    if (!shader_alias_hash_valid) shader_alias_hash_rebuild();
    slot = shader_alias_hash_slot(stage, from);
    for (;;) {
        uint16_t entry = shader_alias_hash[slot];
        uint32_t index;
        if (entry == 0) return 0;
        index = (uint32_t)entry - 1u;
        if (shader_aliases[index].stage == stage && shader_aliases[index].from == from) {
            *out = shader_aliases[index].to;
            return 1;
        }
        slot = (slot + 1u) & (SIMODER_SHADER_ALIAS_HASH_SIZE - 1u);
    }
}

/**
 * @summary Follow the live alias table for one stage/handle (bounded chain, cycles stopped).
 * @details Each hop is an O(1) hash lookup once the index is current; the empty-table fast path is
 * a single count check, matching the previous linear scan's semantics for duplicate entries.
 */
static uintptr_t translate_shader_handle(uint32_t stage, uintptr_t handle)
{
    uintptr_t current = handle;
    int32_t hops;
    if (!handle || shader_alias_count == 0) return handle;
    for (hops = 0; hops < 8; ++hops) {
        uintptr_t next;
        if (!shader_alias_lookup(stage, current, &next)) break;
        current = next;
        if (current == handle) break;
    }
    return current;
}

/** @summary Drop alias entries whose source or target is `handle` (address reuse). */
static void forget_shader_aliases_for_handle(uint32_t stage, uintptr_t handle)
{
    uint32_t i, out = 0;
    if (!handle || shader_alias_count == 0) return;
    for (i = 0; i < shader_alias_count; ++i) {
        if (shader_aliases[i].stage == stage &&
            (shader_aliases[i].from == handle || shader_aliases[i].to == handle)) {
            continue;
        }
        if (out != i) shader_aliases[out] = shader_aliases[i];
        out++;
    }
    shader_alias_count = out;
    shader_alias_hash_valid = 0;
}

/** @summary Clear the live alias table (new device; Reset keeps aliases). */
static void clear_shader_aliases(void)
{
    shader_alias_count = 0;
    shader_alias_hash_valid = 0;
}

/**
 * @summary Apply creation-time shadow/alias cleanup for one new shader handle.
 * @details A released D3D9 shader address may be reused by a later `Create*Shader`; any stale
 * alias mapping or shadow classification for that address must be dropped before the new handle is
 * observed by Rust or bound.
 */
static void note_created_shader(uint32_t stage, uintptr_t handle, int32_t is_shadow)
{
    if (!handle) return;
    forget_shader_aliases_for_handle(stage, handle);
    if (stage == SIMODER_SHADER_STAGE_VS) {
        if (is_shadow) {
            record_shadow_vertex_shader((IDirect3DVertexShader9 *)handle);
        } else {
            remove_shadow_vertex_shader((IDirect3DVertexShader9 *)handle);
        }
    }
}

/**
 * @summary Promote the shadow-VS classification from an aliased source handle to its target.
 * @details Removes the superseded source entry so repeated hot swaps keep the 8-entry shadow ledger
 * bounded and the active target discoverable by `is_shadow_vertex_shader`.
 */
static void promote_shadow_alias(uint32_t stage, uintptr_t from, uintptr_t to)
{
    if (stage != SIMODER_SHADER_STAGE_VS || !from || !to || from == to) return;
    if (!is_shadow_vertex_shader((IDirect3DVertexShader9 *)from)) return;
    record_shadow_vertex_shader((IDirect3DVertexShader9 *)to);
    remove_shadow_vertex_shader((IDirect3DVertexShader9 *)from);
}

/**
 * @summary Insert or update one `(stage, from) -> to` alias; returns 0 only when the table is full.
 */
static int32_t alias_set_one(uint32_t stage, uintptr_t from, uintptr_t to)
{
    uint32_t i;
    if (!from || !to || stage > SIMODER_SHADER_STAGE_PS) return 0;
    if (from == to) return 1;
    for (i = 0; i < shader_alias_count; ++i) {
        if (shader_aliases[i].stage == stage && shader_aliases[i].from == from) {
            shader_aliases[i].to = to;
            promote_shadow_alias(stage, from, to);
            return 1;
        }
    }
    if (shader_alias_count >= SIMODER_SHADER_ALIAS_MAX) return 0;
    shader_aliases[shader_alias_count].stage = stage;
    shader_aliases[shader_alias_count].from = from;
    shader_aliases[shader_alias_count].to = to;
    shader_alias_count++;
    shader_alias_hash_valid = 0;
    promote_shadow_alias(stage, from, to);
    return 1;
}

/**
 * @summary Atomically replace the whole alias table with a validated batch.
 * @details Validates every entry into a static staging buffer before publishing; failure leaves the
 * previous alias table untouched so a failed Present swap can roll back new handles without losing
 * the previous generation's live translations.
 */
static int32_t replace_shader_aliases(const simoder_shader_alias *entries, uint32_t count)
{
    static simoder_shader_alias staged[SIMODER_SHADER_ALIAS_MAX];
    uint32_t i;
    if (count > SIMODER_SHADER_ALIAS_MAX || (count > 0 && !entries)) return 0;
    for (i = 0; i < count; ++i) {
        if (entries[i].stage > SIMODER_SHADER_STAGE_PS || !entries[i].from || !entries[i].to) {
            return 0;
        }
    }
    if (count > 0) {
        memcpy(staged, entries, (size_t)count * sizeof(simoder_shader_alias));
    }
    if (count > 0) {
        memcpy(shader_aliases, staged, (size_t)count * sizeof(simoder_shader_alias));
    }
    shader_alias_count = count;
    shader_alias_hash_valid = 0;
    for (i = 0; i < count; ++i) {
        promote_shadow_alias(staged[i].stage, staged[i].from, staged[i].to);
    }
    return 1;
}

#ifdef SIMODER_ALIAS_SELFTEST
/**
 * @summary Host-only self-test for the shader-alias table and its O(1) lookup index.
 * @details Compiled only when the build script defines `SIMODER_ALIAS_SELFTEST` (debug/test
 * profiles). Returns 1 on success or the failing source line number as a positive integer.
 */
#define ALIAS_SELFTEST_CHECK(condition) do { if (!(condition)) return (int32_t)__LINE__; } while (0)
int32_t __cdecl simoder_d3d9_proxy_alias_selftest(void)
{
    simoder_shader_alias batch[3];
    uintptr_t i;
    ALIAS_SELFTEST_CHECK(translate_shader_handle(0, (uintptr_t)0x1001u) == (uintptr_t)0x1001u);
    clear_shader_aliases();
    ALIAS_SELFTEST_CHECK(alias_set_one(0, (uintptr_t)0x1001u, (uintptr_t)0x2001u) == 1);
    ALIAS_SELFTEST_CHECK(alias_set_one(0, (uintptr_t)0x2001u, (uintptr_t)0x3001u) == 1);
    ALIAS_SELFTEST_CHECK(translate_shader_handle(0, (uintptr_t)0x1001u) == (uintptr_t)0x3001u);
    ALIAS_SELFTEST_CHECK(translate_shader_handle(0, (uintptr_t)0x2001u) == (uintptr_t)0x3001u);
    ALIAS_SELFTEST_CHECK(translate_shader_handle(0, (uintptr_t)0x3001u) == (uintptr_t)0x3001u);
    ALIAS_SELFTEST_CHECK(translate_shader_handle(1, (uintptr_t)0x1001u) == (uintptr_t)0x1001u);
    /* Updating an existing key keeps the current hash index valid. */
    ALIAS_SELFTEST_CHECK(alias_set_one(0, (uintptr_t)0x1001u, (uintptr_t)0x4001u) == 1);
    ALIAS_SELFTEST_CHECK(translate_shader_handle(0, (uintptr_t)0x1001u) == (uintptr_t)0x4001u);
    /* A cycle returns the starting handle within the bounded eight-hop walk. */
    ALIAS_SELFTEST_CHECK(alias_set_one(0, (uintptr_t)0x5001u, (uintptr_t)0x5002u) == 1);
    ALIAS_SELFTEST_CHECK(alias_set_one(0, (uintptr_t)0x5002u, (uintptr_t)0x5001u) == 1);
    ALIAS_SELFTEST_CHECK(translate_shader_handle(0, (uintptr_t)0x5001u) == (uintptr_t)0x5001u);
    /* Stages are independent keys. */
    ALIAS_SELFTEST_CHECK(alias_set_one(1, (uintptr_t)0x1001u, (uintptr_t)0x7001u) == 1);
    ALIAS_SELFTEST_CHECK(translate_shader_handle(0, (uintptr_t)0x1001u) == (uintptr_t)0x4001u);
    ALIAS_SELFTEST_CHECK(translate_shader_handle(1, (uintptr_t)0x1001u) == (uintptr_t)0x7001u);
    /* A ten-link chain stops after eight hops, preserving the previous bound. */
    clear_shader_aliases();
    for (i = 0; i < 10u; ++i) {
        ALIAS_SELFTEST_CHECK(alias_set_one(0, (uintptr_t)0x60000u + i * 16u,
            (uintptr_t)0x60000u + (i + 1u) * 16u) == 1);
    }
    ALIAS_SELFTEST_CHECK(translate_shader_handle(0, (uintptr_t)0x60000u) ==
        (uintptr_t)0x60000u + 8u * 16u);
    /* Fill to capacity and verify every key resolves; the next insert is refused. */
    clear_shader_aliases();
    for (i = 0; i < (uintptr_t)SIMODER_SHADER_ALIAS_MAX; ++i) {
        ALIAS_SELFTEST_CHECK(alias_set_one(0, (uintptr_t)0x10000u + i * 16u,
            (uintptr_t)0x20000u + i * 16u) == 1);
    }
    ALIAS_SELFTEST_CHECK(alias_set_one(0, (uintptr_t)0x90000u, (uintptr_t)0x90010u) == 0);
    for (i = 0; i < (uintptr_t)SIMODER_SHADER_ALIAS_MAX; ++i) {
        ALIAS_SELFTEST_CHECK(translate_shader_handle(0, (uintptr_t)0x10000u + i * 16u) ==
            (uintptr_t)0x20000u + i * 16u);
    }
    /* Batch replacement: duplicate keys keep first-wins semantics and invalid batches fail closed. */
    batch[0].stage = 0;
    batch[0].from = (uintptr_t)0x30000u;
    batch[0].to = (uintptr_t)0x40000u;
    batch[1].stage = 0;
    batch[1].from = (uintptr_t)0x30000u;
    batch[1].to = (uintptr_t)0x50000u;
    batch[2].stage = 0;
    batch[2].from = (uintptr_t)0x31000u;
    batch[2].to = (uintptr_t)0x41000u;
    ALIAS_SELFTEST_CHECK(replace_shader_aliases(batch, 3u) == 1);
    ALIAS_SELFTEST_CHECK(translate_shader_handle(0, (uintptr_t)0x30000u) == (uintptr_t)0x40000u);
    ALIAS_SELFTEST_CHECK(translate_shader_handle(0, (uintptr_t)0x31000u) == (uintptr_t)0x41000u);
    ALIAS_SELFTEST_CHECK(translate_shader_handle(0, (uintptr_t)0x10000u) == (uintptr_t)0x10000u);
    batch[1].stage = SIMODER_SHADER_STAGE_PS + 1u;
    ALIAS_SELFTEST_CHECK(replace_shader_aliases(batch, 3u) == 0);
    ALIAS_SELFTEST_CHECK(translate_shader_handle(0, (uintptr_t)0x30000u) == (uintptr_t)0x40000u);
    /* Address-reuse cleanup drops entries whose source or target is the released handle. */
    forget_shader_aliases_for_handle(0, (uintptr_t)0x40000u);
    /* Removing the first duplicate exposes the second entry, matching the old linear scan. */
    ALIAS_SELFTEST_CHECK(translate_shader_handle(0, (uintptr_t)0x30000u) == (uintptr_t)0x50000u);
    ALIAS_SELFTEST_CHECK(translate_shader_handle(0, (uintptr_t)0x31000u) == (uintptr_t)0x41000u);
    ALIAS_SELFTEST_CHECK(replace_shader_aliases(NULL, 0u) == 1);
    ALIAS_SELFTEST_CHECK(translate_shader_handle(0, (uintptr_t)0x31000u) == (uintptr_t)0x31000u);
    ALIAS_SELFTEST_CHECK(alias_set_one(0, 0u, (uintptr_t)0x10u) == 0);
    ALIAS_SELFTEST_CHECK(alias_set_one(SIMODER_SHADER_STAGE_PS + 1u, (uintptr_t)0x10u,
        (uintptr_t)0x20u) == 0);
    ALIAS_SELFTEST_CHECK(alias_set_one(0, (uintptr_t)0x50u, (uintptr_t)0x50u) == 1);
    ALIAS_SELFTEST_CHECK(translate_shader_handle(0, (uintptr_t)0x50u) == (uintptr_t)0x50u);
    clear_shader_aliases();
    return 1;
}
#undef ALIAS_SELFTEST_CHECK
#endif

#ifdef SIMODER_ALIAS_SELFTEST
/**
 * @summary Microbenchmark helper comparing the O(1) alias lookup with the previous linear scan.
 * @param hash_lookup Non-zero to exercise `translate_shader_handle`; zero runs a local first-match
 * linear scan over the same full 1024-entry table.
 * @param iterations Number of lookups to run over the table.
 * @return Resolved lookup count (both modes must match), or a negative error code.
 */
int32_t __cdecl simoder_d3d9_proxy_alias_bench(int32_t hash_lookup, uint32_t iterations)
{
    simoder_shader_alias batch[SIMODER_SHADER_ALIAS_MAX];
    uint32_t i, n, found = 0;
    for (i = 0; i < SIMODER_SHADER_ALIAS_MAX; ++i) {
        batch[i].stage = 0;
        batch[i].from = (uintptr_t)0x10000u + (uintptr_t)i * 16u;
        batch[i].to = (uintptr_t)0x20000u + (uintptr_t)i * 16u;
    }
    if (!replace_shader_aliases(batch, SIMODER_SHADER_ALIAS_MAX)) return -1;
    for (n = 0; n < iterations; ++n) {
        uint32_t index = n % SIMODER_SHADER_ALIAS_MAX;
        uintptr_t key = (uintptr_t)0x10000u + (uintptr_t)index * 16u;
        uintptr_t translated;
        if (hash_lookup) {
            translated = translate_shader_handle(0, key);
        } else {
            uint32_t j;
            translated = key;
            for (j = 0; j < shader_alias_count; ++j) {
                if (shader_aliases[j].stage == 0 && shader_aliases[j].from == translated) {
                    translated = shader_aliases[j].to;
                    break;
                }
            }
        }
        if (translated != (uintptr_t)0x20000u + (uintptr_t)index * 16u) return -2;
        found++;
    }
    clear_shader_aliases();
    return (int32_t)found;
}
#endif

/**
 * @summary Rebind the currently bound VS/PS through the alias table using saved originals.
 * @details Used after `Present` commits a pending generation and after a state-block `Apply`
 * restores cached shader handles. Get* results carry one COM reference and are always released;
 * only a changed handle is re-bound, and the shadow-VS gate state follows the translated handle.
 */
static void translate_bound_shaders(IDirect3DDevice9 *device)
{
    IDirect3DVertexShader9 *vs = NULL;
    IDirect3DPixelShader9 *ps = NULL;
    if (!device || shader_alias_count == 0) return;
    simoder_in_proxy_call++;
    if (SUCCEEDED(IDirect3DDevice9_GetVertexShader(device, &vs)) && vs) {
        uintptr_t translated = translate_shader_handle(SIMODER_SHADER_STAGE_VS, (uintptr_t)vs);
        IDirect3DVertexShader9 *target = (IDirect3DVertexShader9 *)translated;
        set_vertex_shader_proc set_vs =
            (set_vertex_shader_proc)dispatch_slot(0, 0, SLOT_SET_VERTEX_SHADER);
        int32_t applied = 0;
        if (target && target != vs && set_vs && SUCCEEDED(set_vs(device, target))) {
            applied = 1;
        }
        if (applied) {
            current_vertex_shader = target;
            current_vertex_shader_is_shadow =
                is_shadow_vertex_shader(vs) || is_shadow_vertex_shader(target);
            if (current_vertex_shader_is_shadow) record_shadow_vertex_shader(target);
        } else {
            current_vertex_shader = vs;
            current_vertex_shader_is_shadow = is_shadow_vertex_shader(vs);
            if (current_vertex_shader_is_shadow) record_shadow_vertex_shader(vs);
        }
        IDirect3DVertexShader9_Release(vs);
    }
    if (SUCCEEDED(IDirect3DDevice9_GetPixelShader(device, &ps)) && ps) {
        uintptr_t translated = translate_shader_handle(SIMODER_SHADER_STAGE_PS, (uintptr_t)ps);
        IDirect3DPixelShader9 *target = (IDirect3DPixelShader9 *)translated;
        set_pixel_shader_proc set_ps =
            (set_pixel_shader_proc)dispatch_slot(0, 0, SLOT_SET_PIXEL_SHADER);
        if (target && target != ps && set_ps) {
            (void)set_ps(device, target);
        }
        IDirect3DPixelShader9_Release(ps);
    }
    simoder_in_proxy_call--;
}

/**
 * @summary Whether four floats are the retail `(1,1,1,1)` identity the shadow bank must carry.
 */
static int32_t is_retail_identity(const float *v)
{
    return v[0] == 1.0f && v[1] == 1.0f && v[2] == 1.0f && v[3] == 1.0f;
}

/**
 * @summary Whether `(kind, start_register, vector4f_count)` names one of the three shadow constant
 * banks captured for the `worldToLight`/`shadowFrustumInfo` rescale investigation.
 * @details Must match `shadow_bank` in `region_engine/shadow_capture.rs`: PS `c3..c6` (worldToLight
 * 4x4), PS `c3` (shadowFrustumInfo), VS `c0` (shadowFrustumInfo) — the CTAB register sets of the
 * shadow apply programs.
 */
static int32_t shadow_bank_matches(uint32_t kind, uint32_t start_register, uint32_t vector4f_count)
{
#define SIMODER_SHADOW_BANK_MATCH(bank_kind, bank_start, bank_count) \
    if (kind == (bank_kind) && start_register == (bank_start) && vector4f_count == (bank_count)) return 1;
    SHADOW_BANK_LIST(SIMODER_SHADOW_BANK_MATCH)
#undef SIMODER_SHADOW_BANK_MATCH
    return 0;
}

/**
 * @summary Copy a matched shadow constant bank into a bounded stack buffer and forward it to Rust.
 * @details Value-only observation: the caller always forwards the original call unmodified. The copy
 * is bounded to 16 floats (64 bytes); the larger-bank refusal is defensive because
 * `shadow_bank_matches` only admits `count` 1 or 4. The stack buffer is borrowed by the callback and
 * valid only for the duration of the call.
 */
static void capture_shadow_const(
    uintptr_t device, uint32_t kind, uint32_t start_register,
    const float *constant_data, uint32_t vector4f_count)
{
    float buffer[SHADOW_CAPTURE_MAX_FLOATS];
    if (!shadow_capture_active || !proxy_cb.on_shadow_const || !constant_data) {
        return;
    }
    if (!shadow_bank_matches(kind, start_register, vector4f_count)) {
        return;
    }
    if (vector4f_count > SHADOW_CAPTURE_MAX_VECTOR4F) {
        /* Defensive only: report a refused (null-data) upload instead of overflowing the buffer. */
        proxy_cb.on_shadow_const(device, kind, start_register, vector4f_count, NULL);
        return;
    }
    memcpy(buffer, constant_data, vector4f_count * 4u * sizeof(float));
    proxy_cb.on_shadow_const(device, kind, start_register, vector4f_count, buffer);
}

static HRESULT STDMETHODCALLTYPE proxy_set_vs_const_f(
    IDirect3DDevice9 *device, UINT start_register, const float *constant_data, UINT vector4f_count)
{
    set_vs_const_f_proc original = (set_vs_const_f_proc)dispatch_slot(0, 0, SLOT_SET_VS_CONST_F);
    if (!original) return D3DERR_INVALIDCALL;

    if (simoder_in_proxy_call == 0) {
        capture_shadow_const((uintptr_t)device, SHADOW_KIND_VS, (uint32_t)start_register,
            constant_data, (uint32_t)vector4f_count);
        /* Value override: a custom city whose bound VS is the `shadowFrustumInfo` VS forwards
           the retail `(1,1,1,1)` identity instead of the engine's city-scaled frustum info, so the
           shadow frustum stays camera-bound and the shadow renders full-scale exactly like Vanilla.
           The capture above still observes the engine's value; this only changes what is uploaded.
           `shadow_capture_active` is `custom` (published by `activation.rs`), so vanilla / menu /
           region-view never reach here. */
        if (shadow_capture_active && current_vertex_shader_is_shadow
            && start_register == 0 && vector4f_count == 1
            && constant_data && !is_retail_identity(constant_data)) {
            static const float identity[4] = { 1.0f, 1.0f, 1.0f, 1.0f };
            constant_data = identity;
            if (proxy_cb.on_shadow_override) {
                proxy_cb.on_shadow_override((uintptr_t)device);
            }
        }
    }

    if (simoder_in_proxy_call == 0 && proxy_cb.on_set_vs_const_f) {
        int32_t clamped = proxy_cb.on_set_vs_const_f(
            (uintptr_t)device, (uint32_t)start_register, (uint32_t)vector4f_count);
        if (clamped < 0) {
            return D3D_OK;
        }
        vector4f_count = (UINT)clamped;
    }
    return original(device, start_register, constant_data, vector4f_count);
}

static HRESULT STDMETHODCALLTYPE proxy_set_ps_const_f(
    IDirect3DDevice9 *device, UINT start_register, const float *constant_data, UINT vector4f_count)
{
    set_ps_const_f_proc original = (set_ps_const_f_proc)dispatch_slot(0, 0, SLOT_SET_PS_CONST_F);
    if (!original) return D3DERR_INVALIDCALL;

    if (simoder_in_proxy_call == 0) {
        capture_shadow_const((uintptr_t)device, SHADOW_KIND_PS, (uint32_t)start_register,
            constant_data, (uint32_t)vector4f_count);
    }

    if (simoder_in_proxy_call == 0 && proxy_cb.on_set_ps_const_f) {
        int32_t clamped = proxy_cb.on_set_ps_const_f(
            (uintptr_t)device, (uint32_t)start_register, (uint32_t)vector4f_count);
        if (clamped < 0) {
            return D3D_OK;
        }
        vector4f_count = (UINT)clamped;
    }
    return original(device, start_register, constant_data, vector4f_count);
}

static int32_t slot_opted_in(int32_t slot_kind)
{
    return (proxy_enabled_mask & (1u << (uint32_t)slot_kind)) != 0;
}

/**
 * @summary Re-assert the retail shadow-frustum identity after a D3D9 state block is applied.
 * @details `IDirect3DStateBlock9::Apply` replays the recorded shader/constant state directly in the
 * driver, bypassing the `SetVertexShader`/`SetVertexShaderConstantF` device vtable slots. For a
 * custom city (`shadow_capture_active`), re-query the now-bound vertex shader and, when it is a
 * recorded `shadowFrustumInfo` VS handle, upload the retail `(1,1,1,1)` identity to `c0` and report
 * the override once per city-load epoch. The original call is always forwarded byte-for-byte and no
 * other device state is touched.
 * After every successful replay the Rust observer is also notified so the chunk renderer re-arms
 * its reserved VS/PS constant-bank flush (`c250..=c255`, `c218..=c222`), which a state block can
 * otherwise silently restore to stale values.
 */
static HRESULT STDMETHODCALLTYPE proxy_apply_state_block(IDirect3DStateBlock9 *state_block)
{
    apply_state_block_proc original =
        (apply_state_block_proc)dispatch_slot(0, 0, SLOT_APPLY_STATE_BLOCK);
    HRESULT result;
    if (!original) return D3DERR_INVALIDCALL;

    result = original(state_block);

    if (simoder_in_proxy_call == 0 && SUCCEEDED(result) && proxy_cb.on_state_block_applied) {
        proxy_cb.on_state_block_applied();
    }
    if (simoder_in_proxy_call == 0 && SUCCEEDED(result) &&
        (shadow_capture_active || shader_alias_count > 0)) {
        IDirect3DDevice9 *device = NULL;
        IDirect3DVertexShader9 *bound = NULL;
        if (SUCCEEDED(IDirect3DStateBlock9_GetDevice(state_block, &device)) && device) {
            /* A state block replay bypasses `SetVertexShader`/`SetPixelShader`; translate the
               restored handles before re-asserting the shadow identity. */
            if (shader_alias_count > 0) {
                translate_bound_shaders(device);
            }
            if (SUCCEEDED(IDirect3DDevice9_GetVertexShader(device, &bound)) && bound) {
                if (is_shadow_vertex_shader(bound)) {
                    set_vs_const_f_proc set_vs =
                        (set_vs_const_f_proc)dispatch_slot(0, 0, SLOT_SET_VS_CONST_F);
                    if (set_vs) {
                        static const float identity[4] = { 1.0f, 1.0f, 1.0f, 1.0f };
                        simoder_in_proxy_call++;
                        set_vs(device, 0, identity, 1);
                        simoder_in_proxy_call--;
                        if (proxy_cb.on_shadow_override) {
                            proxy_cb.on_shadow_override((uintptr_t)device);
                        }
                    }
                }
                IDirect3DVertexShader9_Release(bound);
            }
            IDirect3DDevice9_Release(device);
        }
    }
    return result;
}

/**
 * @summary Hook one `IDirect3DStateBlock9` object's `Apply` slot so a state-block replay that
 * re-binds the `shadowFrustumInfo` VS can be re-gated.
 * @details `Apply` lives on `IDirect3DStateBlock9` (vtable slot 5), not `IDirect3DDevice9`; the
 * engine restores bound shaders by replaying a recorded state block, which never calls the device's
 * `SetVertexShader` vtable slot. All state blocks created by the system `d3d9.dll` share one vtable,
 * so the single `dispatch_slot` install is deduplicated by `device_proxy::native::install_slot`.
 */
static void patch_state_block_apply(IDirect3DStateBlock9 *state_block)
{
    if (!state_block || !dispatch_slot || !slot_opted_in(SLOT_APPLY_STATE_BLOCK)) {
        return;
    }
    dispatch_slot((uintptr_t)&state_block->lpVtbl->Apply,
        (uintptr_t)proxy_apply_state_block, SLOT_APPLY_STATE_BLOCK);
}

/**
 * @summary Forward `CreateStateBlock` and hook the returned state block's `Apply` slot.
 */
static HRESULT STDMETHODCALLTYPE proxy_create_state_block(
    IDirect3DDevice9 *device, D3DSTATEBLOCKTYPE type, IDirect3DStateBlock9 **state_block)
{
    create_state_block_proc original =
        (create_state_block_proc)dispatch_slot(0, 0, SLOT_CREATE_STATE_BLOCK);
    HRESULT result;
    if (!original) return D3DERR_INVALIDCALL;

    result = original(device, type, state_block);
    if (simoder_in_proxy_call == 0 && SUCCEEDED(result) && state_block && *state_block) {
        patch_state_block_apply(*state_block);
    }
    return result;
}

/**
 * @summary Forward `EndStateBlock` and hook the returned state block's `Apply` slot.
 */
static HRESULT STDMETHODCALLTYPE proxy_end_state_block(
    IDirect3DDevice9 *device, IDirect3DStateBlock9 **state_block)
{
    end_state_block_proc original =
        (end_state_block_proc)dispatch_slot(0, 0, SLOT_END_STATE_BLOCK);
    HRESULT result;
    if (!original) return D3DERR_INVALIDCALL;

    result = original(device, state_block);
    if (simoder_in_proxy_call == 0 && SUCCEEDED(result) && state_block && *state_block) {
        patch_state_block_apply(*state_block);
    }
    return result;
}

static HRESULT STDMETHODCALLTYPE proxy_create_device(
    IDirect3D9 *factory, UINT adapter, D3DDEVTYPE type, HWND window, DWORD flags,
    D3DPRESENT_PARAMETERS *params, IDirect3DDevice9 **device)
{
    create_device_proc original = (create_device_proc)dispatch_slot(0, 0, SLOT_CREATE_DEVICE);
    HRESULT result;
    if (!original) return D3DERR_INVALIDCALL;

    result = original(factory, adapter, type, window, flags, params, device);
    if (SUCCEEDED(result) && device && *device && !(flags & D3DCREATE_ADAPTERGROUP_DEVICE)) {
        IDirect3DDevice9Vtbl *vtbl = (*device)->lpVtbl;
        /* A recreated device (device-lost recovery) invalidates the previous device's shader
           handles; clear the shadow-VS ledger before the new device can bind a reused address. */
        if (simoder_in_proxy_call == 0) {
            reset_shadow_shader_ledgers();
            clear_shader_aliases();
        }
        if (slot_opted_in(SLOT_RESET)) {
            dispatch_slot((uintptr_t)&vtbl->Reset, (uintptr_t)proxy_reset, SLOT_RESET);
        }
        if (slot_opted_in(SLOT_PRESENT)) {
            dispatch_slot((uintptr_t)&vtbl->Present, (uintptr_t)proxy_present, SLOT_PRESENT);
        }
        if (slot_opted_in(SLOT_CREATE_TEXTURE)) {
            dispatch_slot((uintptr_t)&vtbl->CreateTexture, (uintptr_t)proxy_create_texture,
                SLOT_CREATE_TEXTURE);
        }
        if (slot_opted_in(SLOT_CREATE_RENDER_TARGET)) {
            dispatch_slot((uintptr_t)&vtbl->CreateRenderTarget,
                (uintptr_t)proxy_create_render_target, SLOT_CREATE_RENDER_TARGET);
        }
        if (slot_opted_in(SLOT_SET_RENDER_TARGET)) {
            dispatch_slot((uintptr_t)&vtbl->SetRenderTarget, (uintptr_t)proxy_set_render_target,
                SLOT_SET_RENDER_TARGET);
        }
        if (slot_opted_in(SLOT_CLEAR)) {
            dispatch_slot((uintptr_t)&vtbl->Clear, (uintptr_t)proxy_clear, SLOT_CLEAR);
        }
        if (slot_opted_in(SLOT_SET_VIEWPORT)) {
            dispatch_slot((uintptr_t)&vtbl->SetViewport, (uintptr_t)proxy_set_viewport,
                SLOT_SET_VIEWPORT);
        }
        if (slot_opted_in(SLOT_SET_TEXTURE)) {
            dispatch_slot((uintptr_t)&vtbl->SetTexture, (uintptr_t)proxy_set_texture,
                SLOT_SET_TEXTURE);
        }
        if (slot_opted_in(SLOT_DRAW_PRIMITIVE)) {
            dispatch_slot((uintptr_t)&vtbl->DrawPrimitive, (uintptr_t)proxy_draw_primitive,
                SLOT_DRAW_PRIMITIVE);
        }
        if (slot_opted_in(SLOT_DRAW_INDEXED_PRIMITIVE)) {
            dispatch_slot((uintptr_t)&vtbl->DrawIndexedPrimitive,
                (uintptr_t)proxy_draw_indexed_primitive, SLOT_DRAW_INDEXED_PRIMITIVE);
        }
        if (slot_opted_in(SLOT_CREATE_VERTEX_SHADER)) {
            dispatch_slot((uintptr_t)&vtbl->CreateVertexShader,
                (uintptr_t)proxy_create_vertex_shader, SLOT_CREATE_VERTEX_SHADER);
        }
        if (slot_opted_in(SLOT_SET_VERTEX_SHADER)) {
            dispatch_slot((uintptr_t)&vtbl->SetVertexShader,
                (uintptr_t)proxy_set_vertex_shader, SLOT_SET_VERTEX_SHADER);
        }
        if (slot_opted_in(SLOT_SET_VS_CONST_F)) {
            dispatch_slot((uintptr_t)&vtbl->SetVertexShaderConstantF,
                (uintptr_t)proxy_set_vs_const_f, SLOT_SET_VS_CONST_F);
        }
        if (slot_opted_in(SLOT_SET_PS_CONST_F)) {
            dispatch_slot((uintptr_t)&vtbl->SetPixelShaderConstantF,
                (uintptr_t)proxy_set_ps_const_f, SLOT_SET_PS_CONST_F);
        }
        if (slot_opted_in(SLOT_CREATE_PIXEL_SHADER)) {
            dispatch_slot((uintptr_t)&vtbl->CreatePixelShader,
                (uintptr_t)proxy_create_pixel_shader, SLOT_CREATE_PIXEL_SHADER);
        }
        if (slot_opted_in(SLOT_SET_PIXEL_SHADER)) {
            dispatch_slot((uintptr_t)&vtbl->SetPixelShader,
                (uintptr_t)proxy_set_pixel_shader, SLOT_SET_PIXEL_SHADER);
        }
        if (slot_opted_in(SLOT_CREATE_STATE_BLOCK)) {
            dispatch_slot((uintptr_t)&vtbl->CreateStateBlock,
                (uintptr_t)proxy_create_state_block, SLOT_CREATE_STATE_BLOCK);
        }
        if (slot_opted_in(SLOT_END_STATE_BLOCK)) {
            dispatch_slot((uintptr_t)&vtbl->EndStateBlock,
                (uintptr_t)proxy_end_state_block, SLOT_END_STATE_BLOCK);
        }
        if (proxy_cb.on_device_created) {
            simoder_in_proxy_call++;
            proxy_cb.on_device_created((uintptr_t)*device);
            simoder_in_proxy_call--;
        }
    }
    return result;
}

/* ============================================================================================
 * Public FFI entrypoints called by `device_proxy/native.rs`, `win32_frame_capture.rs`, `diagnostic_seams`
 * ============================================================================================ */

int32_t __cdecl simoder_d3d9_proxy_init(
    slot_access access, uint32_t enabled_mask,
    const simoder_d3d9_proxy_callbacks *callbacks, uint32_t callbacks_size)
{
    if (!access || !callbacks || callbacks_size != (uint32_t)sizeof(simoder_d3d9_proxy_callbacks)) {
        return 0;
    }
    dispatch_slot = access;
    proxy_enabled_mask = enabled_mask;
    memcpy(&proxy_cb, callbacks, sizeof proxy_cb);
    return 1;
}

void __cdecl simoder_d3d9_capture_factory(IDirect3D9 *factory)
{
    if (!factory || !dispatch_slot) {
        return;
    }
    dispatch_slot((uintptr_t)&factory->lpVtbl->CreateDevice,
        (uintptr_t)proxy_create_device, SLOT_CREATE_DEVICE);
}

void __cdecl simoder_d3d9_shadow_capture_set_active(int32_t active)
{
    shadow_capture_active = (active != 0);
}

int32_t __cdecl simoder_d3d9_proxy_set_vs_const_f(
    uintptr_t device_ptr, uint32_t start_register, const float *data, uint32_t vector4f_count)
{
    IDirect3DDevice9 *device = (IDirect3DDevice9 *)device_ptr;
    set_vs_const_f_proc original;
    HRESULT hr;
    if (!device || !data || vector4f_count == 0) return (int32_t)D3DERR_INVALIDCALL;
    original = dispatch_slot ? (set_vs_const_f_proc)dispatch_slot(0, 0, SLOT_SET_VS_CONST_F) : NULL;
    simoder_in_proxy_call++;
    hr = original
        ? original(device, (UINT)start_register, data, (UINT)vector4f_count)
        : IDirect3DDevice9_SetVertexShaderConstantF(device, (UINT)start_register, data, (UINT)vector4f_count);
    simoder_in_proxy_call--;
    return (int32_t)hr;
}

int32_t __cdecl simoder_d3d9_proxy_set_ps_const_f(
    uintptr_t device_ptr, uint32_t start_register, const float *data, uint32_t vector4f_count)
{
    IDirect3DDevice9 *device = (IDirect3DDevice9 *)device_ptr;
    set_ps_const_f_proc original;
    HRESULT hr;
    if (!device || !data || vector4f_count == 0) return (int32_t)D3DERR_INVALIDCALL;
    original = dispatch_slot ? (set_ps_const_f_proc)dispatch_slot(0, 0, SLOT_SET_PS_CONST_F) : NULL;
    simoder_in_proxy_call++;
    hr = original
        ? original(device, (UINT)start_register, data, (UINT)vector4f_count)
        : IDirect3DDevice9_SetPixelShaderConstantF(device, (UINT)start_register, data, (UINT)vector4f_count);
    simoder_in_proxy_call--;
    return (int32_t)hr;
}

int32_t __cdecl simoder_d3d9_proxy_set_texture(
    uintptr_t device_ptr, uint32_t sampler, uintptr_t texture_ptr)
{
    IDirect3DDevice9 *device = (IDirect3DDevice9 *)device_ptr;
    set_texture_proc original;
    HRESULT hr;
    if (!device) return (int32_t)D3DERR_INVALIDCALL;
    original = dispatch_slot ? (set_texture_proc)dispatch_slot(0, 0, SLOT_SET_TEXTURE) : NULL;
    simoder_in_proxy_call++;
    hr = original
        ? original(device, (DWORD)sampler, (IDirect3DBaseTexture9 *)texture_ptr)
        : IDirect3DDevice9_SetTexture(device, (DWORD)sampler, (IDirect3DBaseTexture9 *)texture_ptr);
    simoder_in_proxy_call--;
    return (int32_t)hr;
}

int32_t __cdecl simoder_d3d9_proxy_create_texture(
    uintptr_t device_ptr, uint32_t width, uint32_t height, uint32_t levels,
    uint32_t usage, uint32_t format, uint32_t pool, uintptr_t *out_texture)
{
    IDirect3DDevice9 *device = (IDirect3DDevice9 *)device_ptr;
    IDirect3DTexture9 *tex = NULL;
    create_texture_proc original;
    HRESULT hr;
    if (!device || !out_texture) return (int32_t)D3DERR_INVALIDCALL;
    *out_texture = 0;
    original = dispatch_slot ? (create_texture_proc)dispatch_slot(0, 0, SLOT_CREATE_TEXTURE) : NULL;
    simoder_in_proxy_call++;
    hr = original
        ? original(device, (UINT)width, (UINT)height, (UINT)levels, (DWORD)usage,
            (D3DFORMAT)format, (D3DPOOL)pool, &tex, NULL)
        : IDirect3DDevice9_CreateTexture(device, (UINT)width, (UINT)height, (UINT)levels,
            (DWORD)usage, (D3DFORMAT)format, (D3DPOOL)pool, &tex, NULL);
    simoder_in_proxy_call--;
    if (SUCCEEDED(hr) && tex) {
        *out_texture = (uintptr_t)tex;
    }
    return (int32_t)hr;
}

int32_t __cdecl simoder_d3d9_proxy_upload_rgba8(
    uintptr_t device_ptr, uintptr_t texture_ptr, uint32_t width, uint32_t height,
    const uint8_t *pixels)
{
    IDirect3DDevice9 *device = (IDirect3DDevice9 *)device_ptr;
    IDirect3DTexture9 *texture = (IDirect3DTexture9 *)texture_ptr;
    D3DSURFACE_DESC desc;
    D3DLOCKED_RECT locked;
    HRESULT hr;
    uint32_t row;
    size_t row_bytes;

    if (!device || !texture || !pixels || width == 0 || height == 0 || width > 16384u || height > 16384u) {
        return (int32_t)D3DERR_INVALIDCALL;
    }
    row_bytes = (size_t)width * 4u;
    simoder_in_proxy_call++;
    hr = IDirect3DTexture9_GetLevelDesc(texture, 0, &desc);
    if (FAILED(hr) || desc.Width != width || desc.Height != height ||
        (desc.Format != D3DFMT_A8R8G8B8 && desc.Format != D3DFMT_X8R8G8B8)) {
        simoder_in_proxy_call--;
        return (int32_t)D3DERR_INVALIDCALL;
    }
    if (desc.Pool == D3DPOOL_DEFAULT && !(desc.Usage & D3DUSAGE_DYNAMIC)) {
        /* Upload via a temporary system-memory texture and UpdateTexture. */
        IDirect3DTexture9 *staging = NULL;
        create_texture_proc create_orig =
            dispatch_slot ? (create_texture_proc)dispatch_slot(0, 0, SLOT_CREATE_TEXTURE) : NULL;
        hr = create_orig
            ? create_orig(device, width, height, 1, 0, desc.Format, D3DPOOL_SYSTEMMEM, &staging, NULL)
            : IDirect3DDevice9_CreateTexture(device, width, height, 1, 0, desc.Format,
                D3DPOOL_SYSTEMMEM, &staging, NULL);
        if (SUCCEEDED(hr) && staging) {
            hr = IDirect3DTexture9_LockRect(staging, 0, &locked, NULL, 0);
            if (SUCCEEDED(hr)) {
                if (!locked.pBits || locked.Pitch <= 0 || (size_t)locked.Pitch < row_bytes) {
                    IDirect3DTexture9_UnlockRect(staging, 0);
                    IDirect3DTexture9_Release(staging);
                    simoder_in_proxy_call--;
                    return (int32_t)D3DERR_INVALIDCALL;
                }
                for (row = 0; row < height; ++row) {
                    memcpy((uint8_t *)locked.pBits + (size_t)row * (size_t)locked.Pitch,
                        pixels + (size_t)row * row_bytes, row_bytes);
                }
                IDirect3DTexture9_UnlockRect(staging, 0);
                hr = IDirect3DDevice9_UpdateTexture(device, (IDirect3DBaseTexture9 *)staging,
                    (IDirect3DBaseTexture9 *)texture);
            }
            IDirect3DTexture9_Release(staging);
        }
        simoder_in_proxy_call--;
        return (int32_t)hr;
    }
    hr = IDirect3DTexture9_LockRect(texture, 0, &locked, NULL,
        (desc.Usage & D3DUSAGE_DYNAMIC) ? D3DLOCK_DISCARD : 0);
    if (SUCCEEDED(hr)) {
        if (!locked.pBits || locked.Pitch <= 0 || (size_t)locked.Pitch < row_bytes) {
            IDirect3DTexture9_UnlockRect(texture, 0);
            simoder_in_proxy_call--;
            return (int32_t)D3DERR_INVALIDCALL;
        }
        for (row = 0; row < height; ++row) {
            memcpy((uint8_t *)locked.pBits + (size_t)row * (size_t)locked.Pitch,
                pixels + (size_t)row * row_bytes, row_bytes);
        }
        IDirect3DTexture9_UnlockRect(texture, 0);
    }
    simoder_in_proxy_call--;
    return (int32_t)hr;
}

void __cdecl simoder_d3d9_proxy_release_texture(uintptr_t texture_ptr)
{
    if (texture_ptr) {
        IDirect3DTexture9_Release((IDirect3DTexture9 *)texture_ptr);
    }
}

/* ---- Phase C live shader swap helpers -------------------------------------------------
 * Called by `renderer_bridge::swap` through `device_proxy/native.rs`. They run on the D3D9 render
 * thread inside the Present/Reset callback or host swap, use only the saved original COM entry
 * points, and never allocate heap memory or take a lock. */

int32_t __cdecl simoder_d3d9_proxy_create_shader(
    uintptr_t device_ptr, uint32_t stage, const uint32_t *bytecode, uint32_t byte_len,
    int32_t is_shadow, uintptr_t *out_handle)
{
    IDirect3DDevice9 *device = (IDirect3DDevice9 *)device_ptr;
    HRESULT hr;
    if (!device || !bytecode || !out_handle || byte_len < 8u || (byte_len & 3u) != 0u ||
        byte_len > 32768u || stage > SIMODER_SHADER_STAGE_PS) {
        return (int32_t)D3DERR_INVALIDCALL;
    }
    *out_handle = 0;
    simoder_in_proxy_call++;
    if (stage == SIMODER_SHADER_STAGE_VS) {
        IDirect3DVertexShader9 *vs = NULL;
        create_vertex_shader_proc original = dispatch_slot
            ? (create_vertex_shader_proc)dispatch_slot(0, 0, SLOT_CREATE_VERTEX_SHADER) : NULL;
        hr = original
            ? original(device, (const DWORD *)bytecode, &vs)
            : IDirect3DDevice9_CreateVertexShader(device, (const DWORD *)bytecode, &vs);
        simoder_in_proxy_call--;
        if (SUCCEEDED(hr) && vs) {
            note_created_shader(stage, (uintptr_t)vs, is_shadow);
            *out_handle = (uintptr_t)vs;
        }
        return (int32_t)hr;
    }
    {
        IDirect3DPixelShader9 *ps = NULL;
        create_pixel_shader_proc original = dispatch_slot
            ? (create_pixel_shader_proc)dispatch_slot(0, 0, SLOT_CREATE_PIXEL_SHADER) : NULL;
        hr = original
            ? original(device, (const DWORD *)bytecode, &ps)
            : IDirect3DDevice9_CreatePixelShader(device, (const DWORD *)bytecode, &ps);
        simoder_in_proxy_call--;
        if (SUCCEEDED(hr) && ps) {
            note_created_shader(stage, (uintptr_t)ps, 0);
            *out_handle = (uintptr_t)ps;
        }
        return (int32_t)hr;
    }
}

int32_t __cdecl simoder_d3d9_proxy_set_shader_alias(
    uint32_t stage, uintptr_t from_handle, uintptr_t to_handle)
{
    return alias_set_one(stage, from_handle, to_handle);
}

int32_t __cdecl simoder_d3d9_proxy_replace_shader_aliases(
    const simoder_shader_alias *entries, uint32_t count)
{
    return replace_shader_aliases(entries, count);
}

void __cdecl simoder_d3d9_proxy_clear_shader_aliases(void)
{
    clear_shader_aliases();
}

int32_t __cdecl simoder_d3d9_proxy_release_shader(uint32_t stage, uintptr_t handle_ptr)
{
    if (!handle_ptr || stage > SIMODER_SHADER_STAGE_PS) return 0;
    simoder_in_proxy_call++;
    forget_shader_aliases_for_handle(stage, handle_ptr);
    if (stage == SIMODER_SHADER_STAGE_VS) {
        IDirect3DVertexShader9 *shader = (IDirect3DVertexShader9 *)handle_ptr;
        remove_shadow_vertex_shader(shader);
        IDirect3DVertexShader9_Release(shader);
    } else {
        IDirect3DPixelShader9_Release((IDirect3DPixelShader9 *)handle_ptr);
    }
    simoder_in_proxy_call--;
    return 1;
}

void __cdecl simoder_d3d9_capture_callbacks_init(
    frame_interest interest, frame_claim claim, frame_sink sink, frame_finish finish)
{
    want_frame = interest;
    claim_frame = claim;
    send_frame = sink;
    finish_frame = finish;
}

/**
 * @summary Install the runtime-armed render-target/texture capture callbacks.
 * @details Called by the host diagnostic seam only when an admitted diagnostic mod installs a
 * capture sink. A NULL callback set leaves the capture disarmed; all pointers are process-lifetime
 * functions in the host proxy or the mod. No policy or file output lives here. The host validates
 * the required callbacks and clears them through `simoder_d3d9_capture_disable` on teardown.
 */
void __cdecl simoder_d3d9_rt_dump_init(
    rt_dump_interest interest, rt_dump_accept accept, rt_dump_pixels pixels,
    rt_dump_failed failed, rt_dump_bind bind, rt_dump_texture texture,
    rt_dump_set_texture set_texture_seen)
{
    dump_interest = interest;
    dump_accept = accept;
    dump_pixels = pixels;
    dump_failed = failed;
    dump_bind = bind;
    dump_texture_seen = texture;
    dump_set_texture_seen = set_texture_seen;
    simoder_capture_armed = (interest || accept || pixels || failed || bind || texture
        || set_texture_seen) ? 1 : 0;
}

/**
 * @summary Install the runtime-armed draw-capture callbacks and agree on the record layout.
 * @details Every contract the draw gather relies on is pinned in one handshake: a layout mismatch
 * disarms the capture instead of letting native write a record/layout or shader copy the mod cannot
 * read. The host diagnostic seam passes the mod's callbacks; NULL disarms the draw phases.
 * @param frame Presentation-boundary callback returning non-zero while capture continues.
 * @param sink Per-draw record callback; a negative result ends the capture.
 * @param record_size Size of the native `rt_draw_record` the sink expects.
 * @param prefix_bytes Leading shader-byte prefix capacity the sink expects.
 * @param max_shader_copy_bytes Maximum shader bytes the native gather may copy.
 * @return 1 when the layout matched and callbacks were accepted, 0 when disarmed.
 */
int32_t __cdecl simoder_d3d9_draw_capture_init(
    rt_draw_frame frame, rt_draw_sink sink, uint32_t record_size,
    uint32_t prefix_bytes, uint32_t max_shader_copy_bytes)
{
    draw_frame_observe = frame;
    draw_record_sink = sink;
    draw_capture_active = 0;
    draw_capture_done = 0;
    draw_layout_ok = (frame && sink && record_size == (uint32_t)sizeof(rt_draw_record)
        && prefix_bytes == (uint32_t)RT_DRAW_PREFIX_BYTES
        && max_shader_copy_bytes == (uint32_t)RT_DRAW_MAX_SHADER_COPY_BYTES) ? 1 : 0;
    if (draw_layout_ok) {
        simoder_capture_armed = 1;
    }
    return draw_layout_ok;
}

/**
 * @summary Disarm every generic capture callback and clear the runtime gate.
 * @details Called when the owning diagnostic mod uninstalls or drains. In-flight callbacks on other
 * threads are bounded by the host owner gate; the pointers are plain process-lifetime addresses, so
 * clearing them never frees code.
 */
void __cdecl simoder_d3d9_capture_disable(void)
{
    dump_interest = NULL;
    dump_accept = NULL;
    dump_pixels = NULL;
    dump_failed = NULL;
    dump_bind = NULL;
    dump_texture_seen = NULL;
    dump_set_texture_seen = NULL;
    draw_frame_observe = NULL;
    draw_record_sink = NULL;
    draw_layout_ok = 0;
    draw_capture_active = 0;
    draw_capture_done = 0;
    simoder_capture_armed = 0;
}
