//! Zero-copy D3D11 Blt-model (`DXGI_SWAP_EFFECT_DISCARD`) presenter for `wgpu` D3D12 scenes.
//!
//! Unlike Direct3D 12 and Vulkan flip-model swapchains (`DXGI_SWAP_EFFECT_FLIP_DISCARD`), a
//! classic D3D11 Blt-model swapchain always copies into DWM's redirection bitmap and can never
//! be promoted to DirectFlip / Independent Flip / MPO scanout. On Windows 10 multi-monitor
//! setups with NVIDIA GPUs and active Chromium flip-model windows (issue #30), this matches
//! Wallpaper Engine's D3D11 presentation model and eliminates post-DWM scanout flicker.

use std::cell::RefCell;

use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE, HMODULE, HWND, LUID};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_RESOURCE_MISC_SHARED, D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_UNSPECIFIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter,
    IDXGIFactory4, IDXGIResource1, IDXGISwapChain1,
};
use windows::core::{Interface, PCWSTR};

use crate::context::GpuContext;
use crate::error::{RenderError, Result};

/// RAII guard for a Win32 NT shared handle so it is always closed even on early error returns.
struct OwnedNtHandle(HANDLE);

impl Drop for OwnedNtHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            // SAFETY: Releases the NT shared handle created by `IDXGIResource1::CreateSharedHandle`.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct SharedTargetPair {
    width: u32,
    height: u32,
    render_tex: wgpu::Texture,
    render_view: wgpu::TextureView,
    shared_wgpu_tex: wgpu::Texture,
    shared_d3d11_tex: ID3D11Texture2D,
}

/// Zero-copy D3D12 -> D3D11 Blt-model (`DXGI_SWAP_EFFECT_DISCARD`) monitor surface.
pub(crate) struct D3d11BltSurface {
    d3d11_device: ID3D11Device,
    d3d11_context: ID3D11DeviceContext,
    swap_chain: IDXGISwapChain1,
    pair: RefCell<SharedTargetPair>,
}

impl D3d11BltSurface {
    /// Creates a D3D11 Blt-model swapchain bound to `hwnd_isize` on the exact same GPU adapter
    /// LUID as `gpu`'s D3D12 device, with a shared VRAM surface for zero-copy presentation.
    pub(crate) fn new(
        gpu: &GpuContext,
        hwnd_isize: isize,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let w = width.max(1);
        let h = height.max(1);
        if hwnd_isize == 0 {
            return Err(RenderError::InvalidWindowHandle(
                "null HWND for D3D11 Blt swapchain".to_string(),
            ));
        }

        // SAFETY: Borrows the active D3D12 device solely to read its adapter LUID.
        let luid = unsafe {
            let hal = gpu
                .device()
                .as_hal::<wgpu::hal::api::Dx12>()
                .ok_or_else(|| {
                    RenderError::SurfaceCreation(
                        "D3D11 Blt presentation requires the DX12 wgpu backend".to_string(),
                    )
                })?;
            let raw = hal.raw_device().GetAdapterLuid();
            LUID {
                LowPart: raw.LowPart,
                HighPart: raw.HighPart,
            }
        };

        // SAFETY: Standard DXGI factory creation and LUID adapter lookup.
        let factory: IDXGIFactory4 = unsafe { CreateDXGIFactory1() }
            .map_err(|e| RenderError::SurfaceCreation(format!("CreateDXGIFactory1 failed: {e}")))?;
        // SAFETY: Valid DXGI factory and adapter LUID.
        let adapter: Option<IDXGIAdapter> = unsafe { factory.EnumAdapterByLuid(luid) }.ok();
        let driver_type = if adapter.is_some() {
            D3D_DRIVER_TYPE_UNKNOWN
        } else {
            D3D_DRIVER_TYPE_HARDWARE
        };

        let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        let mut device_opt: Option<ID3D11Device> = None;
        let mut context_opt: Option<ID3D11DeviceContext> = None;
        // SAFETY: Creates a D3D11 device on the same GPU adapter for Blt-model presentation.
        unsafe {
            D3D11CreateDevice(
                adapter.as_ref(),
                driver_type,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device_opt),
                None,
                Some(&mut context_opt),
            )
        }
        .map_err(|e| RenderError::SurfaceCreation(format!("D3D11CreateDevice failed: {e}")))?;

        let d3d11_device = device_opt.ok_or_else(|| {
            RenderError::SurfaceCreation("D3D11CreateDevice returned null device".to_string())
        })?;
        let d3d11_context = context_opt.ok_or_else(|| {
            RenderError::SurfaceCreation("D3D11CreateDevice returned null context".to_string())
        })?;

        // Classic Blt-model swapchain (`DXGI_SWAP_EFFECT_DISCARD`, `Flags = 0`): always copies
        // through DWM's redirection surface and can never promote to DirectFlip / Independent Flip.
        let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w,
            Height: h,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 1,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_UNSPECIFIED,
            Flags: 0,
        };
        let hwnd = HWND(hwnd_isize as *mut _);
        // SAFETY: `d3d11_device` and `hwnd` are valid live handles on this session.
        let swap_chain =
            unsafe { factory.CreateSwapChainForHwnd(&d3d11_device, hwnd, &sc_desc, None, None) }
                .map_err(|e| {
                    RenderError::SurfaceCreation(format!(
                        "CreateSwapChainForHwnd(DXGI_SWAP_EFFECT_DISCARD) failed: {e}"
                    ))
                })?;

        let pair = allocate_shared_pair(gpu, &d3d11_device, w, h)?;

        Ok(Self {
            d3d11_device,
            d3d11_context,
            swap_chain,
            pair: RefCell::new(pair),
        })
    }

    #[must_use]
    pub(crate) const fn format(&self) -> wgpu::TextureFormat {
        wgpu::TextureFormat::Bgra8Unorm
    }

    pub(crate) fn resize(&mut self, gpu: &GpuContext, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        {
            let cur = self.pair.borrow();
            if cur.width == w && cur.height == h {
                return;
            }
        }
        gpu.wait_idle();
        // SAFETY: Flushes pending D3D11 work before resizing swapchain backbuffer.
        unsafe {
            self.d3d11_context.ClearState();
            self.d3d11_context.Flush();
        }
        // SAFETY: No outstanding backbuffer references are held across `ResizeBuffers`.
        let res = unsafe {
            self.swap_chain.ResizeBuffers(
                1,
                w,
                h,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG(0),
            )
        };
        if let Err(err) = res {
            tracing::warn!("D3D11 Blt ResizeBuffers({w}x{h}) failed: {err}");
            return;
        }
        match allocate_shared_pair(gpu, &self.d3d11_device, w, h) {
            Ok(new_pair) => *self.pair.borrow_mut() = new_pair,
            Err(err) => tracing::warn!("D3D11 Blt shared target resize failed: {err}"),
        }
    }

    /// Runs `draw_fn` against the internal `Bgra8Unorm` render target, copies it zero-copy into
    /// the shared D3D11 texture, blits to swapchain backbuffer 0, and presents via D3D11 Blt-model.
    pub(crate) fn render_and_present<F>(&self, gpu: &GpuContext, draw_fn: F) -> Result<()>
    where
        F: FnOnce(&wgpu::TextureView, u32, u32),
    {
        let pair = self.pair.borrow();
        draw_fn(&pair.render_view, pair.width, pair.height);

        // Copy rendered frame into the D3D11-shared VRAM texture (`COPY_DEST` decays cleanly to
        // `COMMON` at command-list end in D3D12).
        let mut encoder = gpu
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("d3d11-blt-share-copy"),
            });
        encoder.copy_texture_to_texture(
            pair.render_tex.as_image_copy(),
            pair.shared_wgpu_tex.as_image_copy(),
            wgpu::Extent3d {
                width: pair.width,
                height: pair.height,
                depth_or_array_layers: 1,
            },
        );
        gpu.queue().submit(std::iter::once(encoder.finish()));
        let _ = gpu.device().poll(wgpu::PollType::wait_indefinitely());

        // SAFETY: D3D12 copy has completed; copy shared texture to swapchain backbuffer 0 and
        // present via classic D3D11 Blt-model (`DXGI_SWAP_EFFECT_DISCARD`).
        unsafe {
            let backbuffer: ID3D11Texture2D = self.swap_chain.GetBuffer(0).map_err(|e| {
                RenderError::SurfaceCreation(format!("D3D11 Blt GetBuffer(0) failed: {e}"))
            })?;
            self.d3d11_context
                .CopyResource(&backbuffer, &pair.shared_d3d11_tex);
            self.swap_chain
                .Present(1, DXGI_PRESENT(0))
                .ok()
                .map_err(|e| {
                    RenderError::SurfaceCreation(format!("D3D11 Blt Present failed: {e}"))
                })?;
        }
        Ok(())
    }
}

fn allocate_shared_pair(
    gpu: &GpuContext,
    d3d11_device: &ID3D11Device,
    width: u32,
    height: u32,
) -> Result<SharedTargetPair> {
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };

    let render_tex = gpu.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("d3d11-blt-render-target"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let render_view = render_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let tex_desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: (D3D11_RESOURCE_MISC_SHARED | D3D11_RESOURCE_MISC_SHARED_NTHANDLE).0 as u32,
    };
    let mut shared_d3d11_opt: Option<ID3D11Texture2D> = None;
    // SAFETY: Valid descriptor and output pointer on live `d3d11_device`.
    unsafe { d3d11_device.CreateTexture2D(&tex_desc, None, Some(&mut shared_d3d11_opt)) }.map_err(
        |e| RenderError::SurfaceCreation(format!("D3D11 CreateTexture2D(shared) failed: {e}")),
    )?;
    let shared_d3d11_tex = shared_d3d11_opt.ok_or_else(|| {
        RenderError::SurfaceCreation("D3D11 CreateTexture2D returned null".to_string())
    })?;

    // SAFETY: Creates an NT shared handle on `shared_d3d11_tex`, wrapped immediately in RAII guard.
    let nt_handle = OwnedNtHandle(unsafe {
        shared_d3d11_tex
            .cast::<IDXGIResource1>()
            .map_err(|e| RenderError::SurfaceCreation(format!("cast IDXGIResource1 failed: {e}")))?
            .CreateSharedHandle(None, GENERIC_ALL.0, PCWSTR::null())
            .map_err(|e| RenderError::SurfaceCreation(format!("CreateSharedHandle failed: {e}")))?
    });

    let mut d3d12_res: Option<hal_windows::Win32::Graphics::Direct3D12::ID3D12Resource> = None;
    // SAFETY: `nt_handle.0` refers to a live shared BGRA8 texture on the exact same GPU adapter.
    // The size and format match the descriptor passed to `create_texture_from_hal`.
    let shared_wgpu_tex = unsafe {
        let hal_texture = {
            let hal_dev = gpu
                .device()
                .as_hal::<wgpu::hal::api::Dx12>()
                .ok_or_else(|| {
                    RenderError::SurfaceCreation(
                        "D3D11 Blt requires the DX12 wgpu backend".to_string(),
                    )
                })?;
            hal_dev
                .raw_device()
                .OpenSharedHandle(
                    hal_windows::Win32::Foundation::HANDLE(nt_handle.0.0),
                    &mut d3d12_res,
                )
                .map_err(|e| {
                    RenderError::SurfaceCreation(format!("D3D12 OpenSharedHandle failed: {e}"))
                })?;
            let res = d3d12_res.ok_or_else(|| {
                RenderError::SurfaceCreation("D3D12 OpenSharedHandle returned null".to_string())
            })?;
            wgpu::hal::dx12::Device::texture_from_raw(
                res,
                wgpu::TextureFormat::Bgra8Unorm,
                wgpu::TextureDimension::D2,
                size,
                1,
                1,
                None,
            )
        };
        gpu.device()
            .create_texture_from_hal::<wgpu::hal::api::Dx12>(
                hal_texture,
                &wgpu::TextureDescriptor {
                    label: Some("d3d11-blt-shared-dst"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Bgra8Unorm,
                    usage: wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                },
                wgpu::TextureUses::PRESENT,
                true,
            )
    };

    Ok(SharedTargetPair {
        width,
        height,
        render_tex,
        render_view,
        shared_wgpu_tex,
        shared_d3d11_tex,
    })
}
