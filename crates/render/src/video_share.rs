//! Hands decoded video frames from Media Foundation (D3D11) to `wgpu` (D3D12) on the same GPU.
//!
//! Without this, frames are decoded on the system's default adapter, read back to system memory and
//! uploaded again to the adapter that draws the wallpaper, 60 times per second.
//!
//! The GPU's video processor converts each frame to RGBA at the size it is drawn, so only that much
//! data is copied afterwards.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE, LUID, RECT};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_QUERY_DESC, D3D11_QUERY_EVENT,
    D3D11_RESOURCE_MISC_SHARED, D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_TEX2D_VPIV,
    D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Device, ID3D11DeviceContext, ID3D11Query,
    ID3D11Texture2D, ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor,
    ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4, IDXGIResource1,
};
use windows::core::{Interface, PCWSTR};

use crate::GpuContext;

/// Frames that can exist at once: one being written, one waiting to be drawn and two the GPU may
/// still be reading.
const MAX_FRAMES: usize = 4;
/// Longest wait for the decoder's copy; it normally takes well under a frame.
const COPY_TIMEOUT: Duration = Duration::from_millis(100);

/// The `wgpu` device frames are shared with.
#[derive(Clone)]
pub(crate) struct ShareTarget {
    device: wgpu::Device,
    luid: LUID,
}

impl ShareTarget {
    /// `None` when `gpu` does not run on D3D12.
    pub(crate) fn new(gpu: &GpuContext) -> Option<Self> {
        // SAFETY: the D3D12 device is only borrowed to read its adapter LUID.
        let luid = unsafe {
            gpu.device()
                .as_hal::<wgpu::hal::api::Dx12>()?
                .raw_device()
                .GetAdapterLuid()
        };
        Some(Self {
            device: gpu.device().clone(),
            luid: LUID {
                LowPart: luid.LowPart,
                HighPart: luid.HighPart,
            },
        })
    }

    /// The adapter that draws the wallpaper.
    pub(crate) fn adapter(&self) -> Option<IDXGIAdapter> {
        // SAFETY: plain DXGI factory creation and lookup.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1().ok()?;
            factory.EnumAdapterByLuid(self.luid).ok()
        }
    }
}

/// A decoded RGBA frame living in GPU memory. Its slot is free again once this is dropped.
pub(crate) struct SharedFrame {
    pub(crate) texture: wgpu::Texture,
    busy: Arc<AtomicBool>,
}

impl Drop for SharedFrame {
    fn drop(&mut self) {
        self.busy.store(false, Ordering::Release);
    }
}

struct Slot {
    output: ID3D11VideoProcessorOutputView,
    texture: wgpu::Texture,
    busy: Arc<AtomicBool>,
}

/// Result of trying to share a frame.
pub(crate) enum Shared {
    Frame(SharedFrame),
    /// Every slot is still in use; skip this frame.
    Full,
    /// This GPU or driver cannot do it.
    Unsupported,
}

/// Decoder-side pool of RGBA textures visible to both APIs.
pub(crate) struct SharedPool {
    target: ShareTarget,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext1,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    copy_done: ID3D11Query,
    width: u32,
    height: u32,
    slots: Vec<Slot>,
}

impl SharedPool {
    /// Converts `source_size` frames to `output_size`. `None` when the GPU has no suitable video
    /// processor.
    pub(crate) fn new(
        target: ShareTarget,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        source_size: (u32, u32),
        output_size: (u32, u32),
    ) -> Option<Self> {
        let video_device: ID3D11VideoDevice = device.cast().ok()?;
        let video_context: ID3D11VideoContext1 = context.cast().ok()?;
        // Only a hint for picking the processor.
        let rate = DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: source_size.0,
            InputHeight: source_size.1,
            OutputFrameRate: rate,
            OutputWidth: output_size.0,
            OutputHeight: output_size.1,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let query = D3D11_QUERY_DESC {
            Query: D3D11_QUERY_EVENT,
            MiscFlags: 0,
        };
        let full = |(w, h): (u32, u32)| RECT {
            left: 0,
            top: 0,
            right: w as i32,
            bottom: h as i32,
        };
        // SAFETY: valid descriptors and output pointers. The processor state is only touched here
        // and by `share`, on the decode thread.
        unsafe {
            let enumerator = video_device.CreateVideoProcessorEnumerator(&content).ok()?;
            let support = enumerator
                .CheckVideoProcessorFormat(DXGI_FORMAT_R8G8B8A8_UNORM)
                .ok()?;
            if support & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32 == 0 {
                return None;
            }
            let processor = video_device.CreateVideoProcessor(&enumerator, 0).ok()?;
            // Drivers may "enhance" video unless told not to.
            video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            video_context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            // Decoder surfaces are padded to whole macroblocks; read the visible part only.
            video_context.VideoProcessorSetStreamSourceRect(
                &processor,
                0,
                true,
                Some(&full(source_size)),
            );
            video_context.VideoProcessorSetStreamDestRect(
                &processor,
                0,
                true,
                Some(&full(output_size)),
            );
            video_context.VideoProcessorSetOutputTargetRect(
                &processor,
                true,
                Some(&full(output_size)),
            );
            video_context.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
            video_context.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            let mut copy_done = None;
            device.CreateQuery(&query, Some(&mut copy_done)).ok()?;
            Some(Self {
                target,
                device: device.clone(),
                context: context.clone(),
                video_device,
                video_context,
                enumerator,
                processor,
                copy_done: copy_done?,
                width: output_size.0,
                height: output_size.1,
                slots: Vec::new(),
            })
        }
    }

    /// Converts a decoder surface into a free slot and waits until the GPU has finished.
    pub(crate) fn share(&mut self, surface: &ID3D11Texture2D, subresource: u32) -> Shared {
        let free = self
            .slots
            .iter()
            .position(|s| !s.busy.load(Ordering::Acquire));
        let slot = match free {
            Some(slot) => slot,
            None if self.slots.len() < MAX_FRAMES => {
                let Some(new) = self.create_slot() else {
                    return Shared::Unsupported;
                };
                self.slots.push(new);
                self.slots.len() - 1
            }
            None => return Shared::Full,
        };
        let entry = &self.slots[slot];
        let input_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: subresource,
                },
            },
        };
        // SAFETY: `surface` is a decoder texture of this device and `subresource` one of its array
        // slices (they have a single mip). The input view outlives the blit.
        let blitted = unsafe {
            let mut input = None;
            if self
                .video_device
                .CreateVideoProcessorInputView(
                    surface,
                    &self.enumerator,
                    &input_desc,
                    Some(&mut input),
                )
                .is_err()
            {
                return Shared::Unsupported;
            }
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: std::mem::ManuallyDrop::new(input),
                ..Default::default()
            };
            let blitted = self.video_context.VideoProcessorBlt(
                &self.processor,
                &entry.output,
                0,
                std::slice::from_ref(&stream),
            );
            std::mem::ManuallyDrop::drop(&mut stream.pInputSurface);
            self.context.End(&self.copy_done);
            self.context.Flush();
            blitted
        };
        if blitted.is_err() {
            return Shared::Unsupported;
        }
        if !self.wait_for_copy() {
            return Shared::Full;
        }
        entry.busy.store(true, Ordering::Release);
        Shared::Frame(SharedFrame {
            texture: entry.texture.clone(),
            busy: Arc::clone(&entry.busy),
        })
    }

    fn wait_for_copy(&self) -> bool {
        let started = Instant::now();
        loop {
            let mut done = 0i32;
            // SAFETY: an event query writes a 4-byte `BOOL`.
            let read = unsafe {
                self.context.GetData(
                    &self.copy_done,
                    Some(std::ptr::from_mut(&mut done).cast()),
                    size_of::<i32>() as u32,
                    0,
                )
            };
            if read.is_err() || started.elapsed() > COPY_TIMEOUT {
                return false;
            }
            if done != 0 {
                return true;
            }
            std::thread::sleep(Duration::from_micros(300));
        }
    }

    fn create_slot(&self) -> Option<Slot> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: self.width,
            Height: self.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED | D3D11_RESOURCE_MISC_SHARED_NTHANDLE).0 as u32,
        };
        let mut source = None;
        // SAFETY: valid descriptor and output pointer.
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut source)) }.ok()?;
        let source: ID3D11Texture2D = source?;
        let view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut output = None;
        // SAFETY: `source` is a render target in a format the processor can write.
        unsafe {
            self.video_device
                .CreateVideoProcessorOutputView(
                    &source,
                    &self.enumerator,
                    &view_desc,
                    Some(&mut output),
                )
                .ok()?;
        }
        // SAFETY: the texture was created with an NT handle, which is closed right after opening it.
        let texture = unsafe {
            let handle = source
                .cast::<IDXGIResource1>()
                .ok()?
                .CreateSharedHandle(None, GENERIC_ALL.0, PCWSTR::null())
                .ok()?;
            let texture = self.open(handle);
            let _ = CloseHandle(handle);
            texture?
        };
        Some(Slot {
            output: output?,
            texture,
            busy: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Opens a shared texture on the `wgpu` device.
    fn open(&self, handle: HANDLE) -> Option<wgpu::Texture> {
        let size = wgpu::Extent3d {
            width: self.width,
            height: self.height,
            depth_or_array_layers: 1,
        };
        let mut resource: Option<hal_windows::Win32::Graphics::Direct3D12::ID3D12Resource> = None;
        // SAFETY: `handle` refers to a live shared texture on the same adapter. The resource matches
        // the size and format given to `wgpu`, starts in the COMMON state and holds a full frame
        // before it is first read.
        unsafe {
            let hal_texture = {
                let device = self.target.device.as_hal::<wgpu::hal::api::Dx12>()?;
                device
                    .raw_device()
                    .OpenSharedHandle(
                        hal_windows::Win32::Foundation::HANDLE(handle.0),
                        &mut resource,
                    )
                    .ok()?;
                wgpu::hal::dx12::Device::texture_from_raw(
                    resource?,
                    wgpu::TextureFormat::Rgba8Unorm,
                    wgpu::TextureDimension::D2,
                    size,
                    1,
                    1,
                    None,
                )
            };
            Some(
                self.target
                    .device
                    .create_texture_from_hal::<wgpu::hal::api::Dx12>(
                        hal_texture,
                        &wgpu::TextureDescriptor {
                            label: Some("vidtex-shared-frame"),
                            size,
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: wgpu::TextureFormat::Rgba8Unorm,
                            usage: wgpu::TextureUsages::COPY_SRC,
                            view_formats: &[],
                            texture_binding_view_dimension: None,
                        },
                        wgpu::TextureUses::PRESENT,
                        true,
                    ),
            )
        }
    }
}
