//! Zero-copy DXGI Desktop Duplication + D3D11 Video Processor (BGRA -> NV12 + GPU scaling).
//!
//! All textures stay strictly in VRAM (`D3D11_USAGE_DEFAULT`). No staging textures,
//! no `Map()`, and zero GPU-to-CPU pixel copies exist anywhere in this module.

use anyhow::{bail, Context, Result};
use tracing::{info, warn};
use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource, DXGI_ERROR_ACCESS_LOST,
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};

pub struct DxgiCapture {
    pub device: ID3D11Device,
    context: ID3D11DeviceContext,
    _video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    video_processor: ID3D11VideoProcessor,
    _vp_enum: ID3D11VideoProcessorEnumerator,
    output_view: ID3D11VideoProcessorOutputView,
    duplication: Option<IDXGIOutputDuplication>,
    output1: IDXGIOutput1,
    /// Persistent VRAM texture holding the latest captured BGRA desktop frame.
    cached_bgra: ID3D11Texture2D,
    /// Input view bound to `cached_bgra` (reused every frame).
    input_view: ID3D11VideoProcessorInputView,
    /// Persistent VRAM NV12 texture shared directly with NVENC (zero-copy!).
    pub nv12_texture: ID3D11Texture2D,
    pub out_width: u32,
    pub out_height: u32,
    has_frame: bool,
}

impl DxgiCapture {
    pub fn new(monitor_index: u32, req_width: u32, req_height: u32, fps: u32) -> Result<Self> {
        unsafe {
            let feature_levels = [D3D_FEATURE_LEVEL_11_0];
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;

            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .context("D3D11CreateDevice failed (hardware + video support required)")?;

            let device = device.context("D3D11CreateDevice returned null device")?;
            let context = context.context("D3D11CreateDevice returned null context")?;

            let dxgi_device: IDXGIDevice = device.cast().context("cast IDXGIDevice")?;
            let adapter = dxgi_device.GetAdapter().context("GetAdapter failed")?;
            let output = adapter
                .EnumOutputs(monitor_index)
                .with_context(|| format!("Monitor index {monitor_index} not found"))?;
            let output_desc = output.GetDesc().context("output.GetDesc failed")?;
            let coords = output_desc.DesktopCoordinates;
            let src_width = (coords.right - coords.left) as u32;
            let src_height = (coords.bottom - coords.top) as u32;
            info!(
                "Monitor #{monitor_index} coords: ({}, {}) -> ({}, {}) = {src_width}x{src_height}",
                coords.left, coords.top, coords.right, coords.bottom
            );

            // NVENC NV12 requires even dimensions.
            let out_width = if req_width == 0 { src_width } else { req_width } & !1;
            let out_height = if req_height == 0 {
                src_height
            } else {
                req_height
            } & !1;

            let output1: IDXGIOutput1 = output.cast().context("cast IDXGIOutput1")?;
            let duplication = output1
                .DuplicateOutput(&device)
                .context("IDXGIOutput1::DuplicateOutput failed (check RDP/fullscreen exclusive)")?;

            // Create VRAM-only cached BGRA texture matching monitor size.
            let bgra_desc = D3D11_TEXTURE2D_DESC {
                Width: src_width,
                Height: src_height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut cached_bgra: Option<ID3D11Texture2D> = None;
            device
                .CreateTexture2D(&bgra_desc, None, Some(&mut cached_bgra))
                .context("CreateTexture2D(cached_bgra) failed")?;
            let cached_bgra = cached_bgra.context("Failed to create cached BGRA VRAM texture")?;

            // Create VRAM-only NV12 output texture registered directly with NVENC.
            let nv12_desc = D3D11_TEXTURE2D_DESC {
                Width: out_width,
                Height: out_height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut nv12_texture: Option<ID3D11Texture2D> = None;
            device
                .CreateTexture2D(&nv12_desc, None, Some(&mut nv12_texture))
                .context("CreateTexture2D(nv12_texture) failed")?;
            let nv12_texture = nv12_texture.context("Failed to create NV12 VRAM texture")?;

            // Fixed-function D3D11 Video Processor: zero-CUDA BGRA -> NV12 + GPU scaling.
            let video_device: ID3D11VideoDevice =
                device.cast().context("cast ID3D11VideoDevice")?;
            let video_context: ID3D11VideoContext =
                context.cast().context("cast ID3D11VideoContext")?;

            let vp_content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: DXGI_RATIONAL {
                    Numerator: fps,
                    Denominator: 1,
                },
                InputWidth: src_width,
                InputHeight: src_height,
                OutputFrameRate: DXGI_RATIONAL {
                    Numerator: fps,
                    Denominator: 1,
                },
                OutputWidth: out_width,
                OutputHeight: out_height,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            };
            let vp_enum = video_device
                .CreateVideoProcessorEnumerator(&vp_content)
                .context("CreateVideoProcessorEnumerator failed")?;
            let video_processor = video_device
                .CreateVideoProcessor(&vp_enum, 0)
                .context("CreateVideoProcessor failed")?;

            // Color space: sRGB full-range input -> BT.709 studio-range NV12 output.
            let in_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
            let out_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                // Nominal_Range = 1 (16..235 studio), YCbCr_Matrix = 1 (BT.709) -> bits [1:2] = 0b01, [3] = 1
                _bitfield: (1 << 1) | (1 << 2) | (1 << 3),
            };
            video_context.VideoProcessorSetStreamColorSpace(&video_processor, 0, &in_cs);
            video_context.VideoProcessorSetOutputColorSpace(&video_processor, &out_cs);

            // Set explicit source/destination rectangles for clean GPU scaling.
            let src_rect = RECT {
                left: 0,
                top: 0,
                right: src_width as i32,
                bottom: src_height as i32,
            };
            let dst_rect = RECT {
                left: 0,
                top: 0,
                right: out_width as i32,
                bottom: out_height as i32,
            };
            video_context.VideoProcessorSetStreamSourceRect(
                &video_processor,
                0,
                true,
                Some(&src_rect),
            );
            video_context.VideoProcessorSetStreamDestRect(
                &video_processor,
                0,
                true,
                Some(&dst_rect),
            );
            video_context.VideoProcessorSetOutputTargetRect(
                &video_processor,
                true,
                Some(&dst_rect),
            );

            let in_view_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV {
                        MipSlice: 0,
                        ArraySlice: 0,
                    },
                },
            };
            let mut input_view: Option<ID3D11VideoProcessorInputView> = None;
            video_device
                .CreateVideoProcessorInputView(
                    &cached_bgra,
                    &vp_enum,
                    &in_view_desc,
                    Some(&mut input_view),
                )
                .context("CreateVideoProcessorInputView(cached_bgra) failed")?;
            let input_view = input_view.context("CreateVideoProcessorInputView returned null")?;

            let out_view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                },
            };
            let mut output_view: Option<ID3D11VideoProcessorOutputView> = None;
            video_device
                .CreateVideoProcessorOutputView(
                    &nv12_texture,
                    &vp_enum,
                    &out_view_desc,
                    Some(&mut output_view),
                )
                .context("CreateVideoProcessorOutputView(nv12_texture) failed")?;
            let output_view =
                output_view.context("CreateVideoProcessorOutputView returned null")?;

            info!(
                "DXGI Desktop Duplication ready: monitor #{monitor_index} ({src_width}x{src_height}) -> NV12 ({out_width}x{out_height}) via D3D11 VideoProcessor (zero-copy VRAM)"
            );

            Ok(Self {
                device,
                context,
                _video_device: video_device,
                video_context,
                video_processor,
                _vp_enum: vp_enum,
                output_view,
                duplication: Some(duplication),
                output1,
                cached_bgra,
                input_view,
                nv12_texture,
                out_width,
                out_height,
                has_frame: false,
            })
        }
    }

    fn recreate_duplication(&mut self) {
        self.duplication = None;
        unsafe {
            match self.output1.DuplicateOutput(&self.device) {
                Ok(d) => {
                    info!("Recovered DXGI Desktop Duplication after access lost");
                    self.duplication = Some(d);
                }
                Err(e) => {
                    warn!("Failed to recreate DXGI duplication (will retry): {e}");
                }
            }
        }
    }

    /// Grabs the next desktop frame (if updated within `timeout_ms`) into `nv12_texture`
    /// purely in VRAM. If the screen didn't change, reuses the last cached GPU frame.
    /// Returns `Ok(true)` if `nv12_texture` holds a valid frame ready to encode.
    pub fn capture_to_nv12(&mut self, timeout_ms: u32) -> Result<bool> {
        if self.duplication.is_none() {
            self.recreate_duplication();
            if self.duplication.is_none() {
                return Ok(self.has_frame);
            }
        }

        let mut got_new_frame = false;
        let mut need_recreate = false;

        unsafe {
            if let Some(dupl) = self.duplication.as_ref() {
                let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
                let mut resource: Option<IDXGIResource> = None;
                let hr = dupl.AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource);

                match hr {
                    Ok(()) => {
                        if let Some(res) = resource {
                            if let Ok(tex) = res.cast::<ID3D11Texture2D>() {
                                self.context.CopyResource(&self.cached_bgra, &tex);
                                self.has_frame = true;
                                got_new_frame = true;
                            }
                        }
                        if let Err(e) = dupl.ReleaseFrame() {
                            warn!("DXGI ReleaseFrame warning: {e}");
                            need_recreate = true;
                        }
                    }
                    Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                        // Screen unchanged — reuse cached GPU frame.
                    }
                    Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => {
                        warn!("DXGI_ERROR_ACCESS_LOST (mode switch / UAC / fullscreen change)");
                        need_recreate = true;
                    }
                    Err(e) => {
                        bail!("DXGI AcquireNextFrame failed: {e}");
                    }
                }
            }
        }

        if need_recreate {
            self.recreate_duplication();
        }

        if !self.has_frame {
            return Ok(false);
        }

        // Convert BGRA -> NV12 (and scale if out != src) purely on Video Processor silicon.
        if got_new_frame {
            unsafe {
                let stream = D3D11_VIDEO_PROCESSOR_STREAM {
                    Enable: true.into(),
                    OutputIndex: 0,
                    InputFrameOrField: 0,
                    PastFrames: 0,
                    FutureFrames: 0,
                    ppPastSurfaces: std::ptr::null_mut(),
                    pInputSurface: std::mem::ManuallyDrop::new(Some(self.input_view.clone())),
                    ppFutureSurfaces: std::ptr::null_mut(),
                    ppPastSurfacesRight: std::ptr::null_mut(),
                    pInputSurfaceRight: std::mem::ManuallyDrop::new(None),
                    ppFutureSurfacesRight: std::ptr::null_mut(),
                };
                self.video_context
                    .VideoProcessorBlt(&self.video_processor, &self.output_view, 0, &[stream])
                    .context("VideoProcessorBlt (BGRA->NV12) failed")?;
            }
        }

        Ok(true)
    }
}
