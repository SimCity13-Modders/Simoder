#define COBJMACROS
#include <d3d9.h>
#include <stdint.h>

/** @summary Consume BGRA rows synchronously while the staging surface stays locked. */
typedef void (__cdecl *frame_sink)(
    uint64_t request, uint32_t width, uint32_t height, int32_t pitch, const uint8_t *pixels);

/** @summary Install a factory or device slot. A zero slot reads the original for that COM method. */
typedef uintptr_t (__cdecl *slot_access)(uintptr_t slot, uintptr_t replacement, int32_t device_slot);

/** @summary Check whether Simoder needs a presentation observation or readback. */
typedef int32_t (__cdecl *frame_interest)(void);

/** @summary Claim a presentation for this window. The out flag requests a pixel copy. */
typedef uint64_t (__cdecl *frame_claim)(uintptr_t window, int32_t *copy_pixels);

/** @summary Complete the capture after releasing the staging surface and presenting. */
typedef void (__cdecl *frame_finish)(uint64_t request, int32_t presented);

typedef HRESULT (STDMETHODCALLTYPE *present_proc)(
    IDirect3DDevice9 *, const RECT *, const RECT *, HWND, const RGNDATA *);
typedef HRESULT (STDMETHODCALLTYPE *create_device_proc)(
    IDirect3D9 *, UINT, D3DDEVTYPE, HWND, DWORD, D3DPRESENT_PARAMETERS *, IDirect3DDevice9 **);

static slot_access dispatch_slot;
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
    sink(request, desc.Width, desc.Height, locked.Pitch, locked.pBits);
    IDirect3DSurface9_UnlockRect(staging);

release:
    if (staging) IDirect3DSurface9_Release(staging);
    if (resolved) IDirect3DSurface9_Release(resolved);
    IDirect3DSurface9_Release(back_buffer);
}

/**
 * @summary Sample the implicit swap chain just before the device presents it.
 * @return The original Present return value.
 */
static HRESULT STDMETHODCALLTYPE present_frame(
    IDirect3DDevice9 *device, const RECT *source, const RECT *destination,
    HWND override_window, const RGNDATA *dirty)
{
    present_proc original = (present_proc)dispatch_slot(0, 0, TRUE);
    uint64_t request = 0;
    if (!original) return D3DERR_INVALIDCALL;

    // Cropped or independently scaled presents have a different coordinate mapping.
    if (want_frame() && !source && !destination) {
        IDirect3DSwapChain9 *swap = NULL;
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
                if (window) {
                    int32_t copy_pixels = 0;
                    request = claim_frame((uintptr_t)window, &copy_pixels);
                    if (request && copy_pixels) {
                        read_back(request, device, swap, send_frame);
                    }
                }
            }
            IDirect3DSwapChain9_Release(swap);
        }
    }
    HRESULT result = original(device, source, destination, override_window, dirty);
    if (request) {
        finish_frame(request, SUCCEEDED(result));
    }
    return result;
}

/**
 * @summary Bind the presentation slot on each successful ordinary D3D9 device creation.
 * @return The original CreateDevice return value.
 */
static HRESULT STDMETHODCALLTYPE create_device(
    IDirect3D9 *factory, UINT adapter, D3DDEVTYPE type, HWND window, DWORD flags,
    D3DPRESENT_PARAMETERS *params, IDirect3DDevice9 **device)
{
    create_device_proc original = (create_device_proc)dispatch_slot(0, 0, FALSE);
    if (!original) return D3DERR_INVALIDCALL;
    HRESULT result = original(factory, adapter, type, window, flags, params, device);
    if (SUCCEEDED(result) && device && *device && params && params->Windowed &&
        !(flags & D3DCREATE_ADAPTERGROUP_DEVICE)) {
        dispatch_slot((uintptr_t)&(*device)->lpVtbl->Present, (uintptr_t)present_frame, TRUE);
    }
    return result;
}

/**
 * @summary Publish immutable callbacks before installing any hook. Called once by the proxy.
 * @param access Process-local slot registration and lookup.
 * @param interest Whether a presentation observation or readback is currently needed.
 * @param claim Request admission from the rendering thread.
 * @param sink Synchronous receiver for CPU pixels on successful transfer.
 * @param finish Completion after presenting and releasing native references.
 */
void __cdecl simoder_d3d9_capture_init(
    slot_access access, frame_interest interest, frame_claim claim, frame_sink sink, frame_finish finish)
{
    dispatch_slot = access;
    want_frame = interest;
    claim_frame = claim;
    send_frame = sink;
    finish_frame = finish;
}

/**
 * @summary Attach to a live IDirect3D9 returned by the genuine factory.
 * @param factory This call borrows the known COM object and retains no references to it.
 */
void __cdecl simoder_d3d9_capture_factory(IDirect3D9 *factory)
{
    dispatch_slot((uintptr_t)&factory->lpVtbl->CreateDevice, (uintptr_t)create_device, FALSE);
}
