//! Zero-copy Direct3D 11 -> NVENC hardware encoder wrapper.
//!
//! Hard rules enforced by construction:
//! - Registers `ID3D11Texture2D` (NV12, VRAM-resident) directly via DirectX 11 interop.
//!   Zero GPU-to-CPU pixel copies occur anywhere in the pipeline.
//! - Hard-disables `Look-ahead` (`enableLookahead = 0`, `enableExtLookahead = 0`,
//!   `lookaheadDepth = 0`) and `Psycho Visual Tuning` (`enableAQ = 0`,
//!   `enableTemporalAQ = 0`, `aqStrength = 0`).
//! - Uses dedicated NVENC silicon only (`P1`–`P4` presets, `LOW_LATENCY` tuning,
//!   `frameIntervalP = 1` with no B-frames, `zeroReorderDelay = 1`).

use crate::nvenc_ffi::*;
use anyhow::{bail, Context, Result};
use libloading::Library;
use std::ffi::c_void;
use synthclip_common::{Codec, NvencPreset};
use tracing::{info, warn};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};

pub struct EncodedPacket {
    pub bytes: Vec<u8>,
    pub is_idr: bool,
    pub _frame_idx: u32,
}

pub struct NvencEncoder {
    _lib: Library,
    fns: NV_ENCODE_API_FUNCTION_LIST,
    encoder: *mut c_void,
    bitstream_buf: *mut c_void,
    registered_tex: *mut c_void,
    _texture: ID3D11Texture2D,
    width: u32,
    height: u32,
    fps: u32,
    frame_idx: u32,
}

// The NVENC session is owned exclusively by the single capture/encode thread.
unsafe impl Send for NvencEncoder {}

impl NvencEncoder {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        device: &ID3D11Device,
        input_texture: ID3D11Texture2D,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        gop_seconds: u32,
        codec: Codec,
        preset: NvencPreset,
    ) -> Result<Self> {
        // Load official NVIDIA driver runtime library directly from System32.
        let lib = unsafe {
            Library::new("nvEncodeAPI64.dll")
                .context("Failed to load nvEncodeAPI64.dll (is an NVIDIA driver installed?)")?
        };

        let max_ver = unsafe {
            let get_ver: libloading::Symbol<PfnNvEncodeAPIGetMaxSupportedVersion> =
                lib.get(b"NvEncodeAPIGetMaxSupportedVersion\0")?;
            let mut v: u32 = 0;
            let status = get_ver(&mut v);
            if status != NV_ENC_SUCCESS {
                bail!("NvEncodeAPIGetMaxSupportedVersion failed with status {status}");
            }
            v
        };
        let driver_major = max_ver >> 4;
        let driver_minor = max_ver & 0xF;
        info!("NVENC driver max supported API: {driver_major}.{driver_minor} (using 12.1)");
        if driver_major < NVENCAPI_MAJOR_VERSION
            || (driver_major == NVENCAPI_MAJOR_VERSION && driver_minor < NVENCAPI_MINOR_VERSION)
        {
            bail!(
                "NVIDIA driver NVENC API {driver_major}.{driver_minor} is older than required 12.1"
            );
        }

        // Populate NV_ENCODE_API_FUNCTION_LIST.
        let mut fns = NV_ENCODE_API_FUNCTION_LIST::default();
        write_u32(&mut fns.raw, 0, NV_ENCODE_API_FUNCTION_LIST_VER);
        unsafe {
            let create: libloading::Symbol<PfnNvEncodeAPICreateInstance> =
                lib.get(b"NvEncodeAPICreateInstance\0")?;
            let status = create(&mut fns);
            if status != NV_ENC_SUCCESS {
                bail!("NvEncodeAPICreateInstance failed with status {status}");
            }
        }

        // Open encode session bound directly to our D3D11 device (zero-copy).
        let mut session_params = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS::default();
        write_u32(
            &mut session_params.raw,
            0,
            NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER,
        );
        write_u32(&mut session_params.raw, 4, NV_ENC_DEVICE_TYPE_DIRECTX);
        write_ptr(&mut session_params.raw, 8, device.as_raw());
        write_u32(&mut session_params.raw, 24, NVENCAPI_VERSION);

        let mut encoder: *mut c_void = std::ptr::null_mut();
        unsafe {
            let open_ex: PfnOpenEncodeSessionEx = fn_at(&fns, FN_OFF_OPEN_ENCODE_SESSION_EX);
            let status = open_ex(&mut session_params, &mut encoder);
            if status != NV_ENC_SUCCESS || encoder.is_null() {
                bail!("nvEncOpenEncodeSessionEx (D3D11) failed with status {status}");
            }
        }

        let encode_guid = match codec {
            Codec::H264 => NV_ENC_CODEC_H264_GUID,
            Codec::Hevc => NV_ENC_CODEC_HEVC_GUID,
        };
        let preset_guid = match preset {
            NvencPreset::P1 => NV_ENC_PRESET_P1_GUID,
            NvencPreset::P2 => NV_ENC_PRESET_P2_GUID,
            NvencPreset::P3 => NV_ENC_PRESET_P3_GUID,
            NvencPreset::P4 => NV_ENC_PRESET_P4_GUID,
        };
        let profile_guid = match codec {
            Codec::H264 => NV_ENC_H264_PROFILE_HIGH_GUID,
            Codec::Hevc => NV_ENC_HEVC_PROFILE_MAIN_GUID,
        };

        // Helper closure to ensure session is destroyed on early failure.
        let result = (|| -> Result<(*mut c_void, *mut c_void)> {
            // Pull preset defaults for LOW_LATENCY tuning.
            let mut preset_cfg = NV_ENC_PRESET_CONFIG::default();
            write_u32(&mut preset_cfg.raw, 0, NV_ENC_PRESET_CONFIG_VER);
            write_u32(&mut preset_cfg.raw, 8, NV_ENC_CONFIG_VER);
            unsafe {
                let get_preset_ex: PfnGetEncodePresetConfigEx =
                    fn_at(&fns, FN_OFF_GET_ENCODE_PRESET_CONFIG_EX);
                let status = get_preset_ex(
                    encoder,
                    encode_guid,
                    preset_guid,
                    NV_ENC_TUNING_INFO_LOW_LATENCY,
                    &mut preset_cfg,
                );
                if status != NV_ENC_SUCCESS {
                    bail!("nvEncGetEncodePresetConfigEx failed with status {status}");
                }
            }

            // Copy preset config (`NV_ENC_CONFIG` starts at offset 8 inside `NV_ENC_PRESET_CONFIG`).
            let mut enc_cfg = NV_ENC_CONFIG::default();
            enc_cfg.raw.copy_from_slice(&preset_cfg.raw[8..8 + 3584]);
            write_u32(&mut enc_cfg.raw, 0, NV_ENC_CONFIG_VER);
            write_guid(&mut enc_cfg.raw, 4, profile_guid);

            let gop_frames = fps.saturating_mul(gop_seconds.max(1));
            write_u32(&mut enc_cfg.raw, 20, gop_frames); // gopLength
            write_i32(&mut enc_cfg.raw, 24, 1); // frameIntervalP = 1 (no B-frames)
            write_u32(&mut enc_cfg.raw, 32, NV_ENC_PARAMS_FRAME_FIELD_MODE_FRAME);

            // Configure Rate Control (CBR, dedicated silicon, NO Look-ahead, NO PVT/AQ).
            let rc_off = 40;
            let avg_bps = bitrate_kbps.saturating_mul(1000);
            let max_bps = avg_bps;
            let vbv_bits = avg_bps; // 1-second VBV buffer for clean quality without spikes
            write_u32(&mut enc_cfg.raw, rc_off, NV_ENC_CONFIG_VER); // unused; keep driver version below
            enc_cfg.raw[rc_off..rc_off + 4]
                .copy_from_slice(&preset_cfg.raw[8 + rc_off..8 + rc_off + 4]);
            write_u32(&mut enc_cfg.raw, rc_off + 4, NV_ENC_PARAMS_RC_CBR);
            write_u32(&mut enc_cfg.raw, rc_off + 20, avg_bps);
            write_u32(&mut enc_cfg.raw, rc_off + 24, max_bps);
            write_u32(&mut enc_cfg.raw, rc_off + 28, vbv_bits);
            write_u32(&mut enc_cfg.raw, rc_off + 32, vbv_bits);

            // Hard-disable Look-ahead and Psycho Visual Tuning (Spatial & Temporal AQ).
            let mut bf = read_u32(&enc_cfg.raw, rc_off + 36);
            bf &= !(RC_BF_ENABLE_AQ
                | RC_BF_ENABLE_LOOKAHEAD
                | RC_BF_ENABLE_TEMPORAL_AQ
                | RC_BF_ENABLE_EXT_LOOKAHEAD
                | RC_BF_AQ_STRENGTH_MASK);
            bf |= RC_BF_ZERO_REORDER_DELAY | RC_BF_DISABLE_IADAPT | RC_BF_DISABLE_BADAPT;
            write_u32(&mut enc_cfg.raw, rc_off + 36, bf);
            write_u16(&mut enc_cfg.raw, rc_off + 90, 0); // lookaheadDepth = 0

            // Repeat SPS/PPS (and VPS for HEVC) on every IDR so every 5s segment stands alone.
            let codec_off = 168;
            match codec {
                Codec::H264 => {
                    let mut h264_bf = read_u32(&enc_cfg.raw, codec_off);
                    h264_bf |= H264_BF_REPEAT_SPSPPS;
                    write_u32(&mut enc_cfg.raw, codec_off, h264_bf);
                    write_u32(&mut enc_cfg.raw, codec_off + 8, gop_frames); // idrPeriod
                }
                Codec::Hevc => {
                    let mut hevc_bf = read_u32(&enc_cfg.raw, codec_off + 16);
                    hevc_bf |= HEVC_BF_REPEAT_SPSPPS;
                    write_u32(&mut enc_cfg.raw, codec_off + 16, hevc_bf);
                    write_u32(&mut enc_cfg.raw, codec_off + 20, gop_frames); // idrPeriod
                }
            }

            // Initialize encoder.
            let mut init_params = NV_ENC_INITIALIZE_PARAMS::default();
            write_u32(&mut init_params.raw, 0, NV_ENC_INITIALIZE_PARAMS_VER);
            write_guid(&mut init_params.raw, 4, encode_guid);
            write_guid(&mut init_params.raw, 20, preset_guid);
            write_u32(&mut init_params.raw, 36, width);
            write_u32(&mut init_params.raw, 40, height);
            write_u32(&mut init_params.raw, 44, width); // darWidth
            write_u32(&mut init_params.raw, 48, height); // darHeight
            write_u32(&mut init_params.raw, 52, fps); // frameRateNum
            write_u32(&mut init_params.raw, 56, 1); // frameRateDen
            write_u32(&mut init_params.raw, 60, 0); // enableEncodeAsync = 0 (sync low-latency)
            write_u32(&mut init_params.raw, 64, 1); // enablePTD = 1
            write_ptr(&mut init_params.raw, 88, &mut enc_cfg);
            write_u32(&mut init_params.raw, 96, width); // maxEncodeWidth
            write_u32(&mut init_params.raw, 100, height); // maxEncodeHeight
            write_u32(&mut init_params.raw, 136, NV_ENC_TUNING_INFO_LOW_LATENCY);

            unsafe {
                let init_enc: PfnInitializeEncoder = fn_at(&fns, FN_OFF_INITIALIZE_ENCODER);
                let status = init_enc(encoder, &mut init_params);
                if status != NV_ENC_SUCCESS {
                    bail!("nvEncInitializeEncoder failed with status {status}");
                }
            }

            // Allocate one reusable bitstream output buffer.
            let mut bs = NV_ENC_CREATE_BITSTREAM_BUFFER::default();
            write_u32(&mut bs.raw, 0, NV_ENC_CREATE_BITSTREAM_BUFFER_VER);
            unsafe {
                let create_bs: PfnCreateBitstreamBuffer =
                    fn_at(&fns, FN_OFF_CREATE_BITSTREAM_BUFFER);
                let status = create_bs(encoder, &mut bs);
                if status != NV_ENC_SUCCESS {
                    bail!("nvEncCreateBitstreamBuffer failed with status {status}");
                }
            }
            let bitstream_buf: *mut c_void = read_ptr(&bs.raw, 16);

            // Register our reusable D3D11 NV12 texture ONCE for zero-copy encoding.
            let mut reg = NV_ENC_REGISTER_RESOURCE::default();
            write_u32(&mut reg.raw, 0, NV_ENC_REGISTER_RESOURCE_VER);
            write_u32(&mut reg.raw, 4, NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX);
            write_u32(&mut reg.raw, 8, width);
            write_u32(&mut reg.raw, 12, height);
            write_u32(&mut reg.raw, 16, 0); // pitch = 0 for D3D11 texture
            write_u32(&mut reg.raw, 20, 0); // subResourceIndex = 0
            write_ptr(&mut reg.raw, 24, input_texture.as_raw());
            write_u32(&mut reg.raw, 40, NV_ENC_BUFFER_FORMAT_NV12);
            write_u32(&mut reg.raw, 44, NV_ENC_BUFFER_USAGE_INPUT_IMAGE);

            unsafe {
                let reg_fn: PfnRegisterResource = fn_at(&fns, FN_OFF_REGISTER_RESOURCE);
                let status = reg_fn(encoder, &mut reg);
                if status != NV_ENC_SUCCESS {
                    let destroy_bs: PfnDestroyBitstreamBuffer =
                        fn_at(&fns, FN_OFF_DESTROY_BITSTREAM_BUFFER);
                    let _ = destroy_bs(encoder, bitstream_buf);
                    bail!(
                        "nvEncRegisterResource (ID3D11Texture2D NV12) failed with status {status}"
                    );
                }
            }
            let registered_tex: *mut c_void = read_ptr(&reg.raw, 32);

            Ok((bitstream_buf, registered_tex))
        })();

        let (bitstream_buf, registered_tex) = match result {
            Ok(handles) => handles,
            Err(e) => {
                unsafe {
                    let destroy: PfnDestroyEncoder = fn_at(&fns, FN_OFF_DESTROY_ENCODER);
                    let _ = destroy(encoder);
                }
                return Err(e);
            }
        };

        info!(
            "NVENC initialized: {} {}x{}@{}fps {}kbps preset={} (Look-ahead=OFF, PVT/AQ=OFF, zero-copy D3D11 NV12)",
            codec.as_str().to_uppercase(),
            width,
            height,
            fps,
            bitrate_kbps,
            preset.as_str().to_uppercase()
        );

        Ok(Self {
            _lib: lib,
            fns,
            encoder,
            bitstream_buf,
            registered_tex,
            _texture: input_texture,
            width,
            height,
            fps,
            frame_idx: 0,
        })
    }

    /// Encodes the current contents of the registered VRAM `ID3D11Texture2D` (NV12)
    /// directly on NVENC silicon with zero CPU pixel copies.
    pub fn encode_frame(&mut self, force_idr: bool) -> Result<EncodedPacket> {
        let mut map = NV_ENC_MAP_INPUT_RESOURCE::default();
        write_u32(&mut map.raw, 0, NV_ENC_MAP_INPUT_RESOURCE_VER);
        write_ptr(&mut map.raw, 16, self.registered_tex);

        unsafe {
            let map_fn: PfnMapInputResource = fn_at(&self.fns, FN_OFF_MAP_INPUT_RESOURCE);
            let status = map_fn(self.encoder, &mut map);
            if status != NV_ENC_SUCCESS {
                bail!("nvEncMapInputResource failed with status {status}");
            }
        }
        let mapped_res: *mut c_void = read_ptr(&map.raw, 24);
        let mapped_fmt = read_u32(&map.raw, 32);

        let frame_idx = self.frame_idx;
        let duration_ticks = 1_000_000u64 / (self.fps.max(1) as u64);
        let timestamp = (frame_idx as u64) * duration_ticks;
        let pic_flags = if force_idr || frame_idx == 0 {
            NV_ENC_PIC_FLAG_FORCEIDR | NV_ENC_PIC_FLAG_OUTPUT_SPSPPS
        } else {
            0
        };

        let mut pic = NV_ENC_PIC_PARAMS::default();
        write_u32(&mut pic.raw, 0, NV_ENC_PIC_PARAMS_VER);
        write_u32(&mut pic.raw, 4, self.width);
        write_u32(&mut pic.raw, 8, self.height);
        write_u32(&mut pic.raw, 12, self.width); // inputPitch
        write_u32(&mut pic.raw, 16, pic_flags);
        write_u32(&mut pic.raw, 20, frame_idx);
        write_u64(&mut pic.raw, 24, timestamp);
        write_u64(&mut pic.raw, 32, duration_ticks);
        write_ptr(&mut pic.raw, 40, mapped_res);
        write_ptr(&mut pic.raw, 48, self.bitstream_buf);
        write_u32(&mut pic.raw, 64, mapped_fmt);
        write_u32(&mut pic.raw, 68, NV_ENC_PIC_STRUCT_FRAME);

        let encode_res = unsafe {
            let enc_fn: PfnEncodePicture = fn_at(&self.fns, FN_OFF_ENCODE_PICTURE);
            enc_fn(self.encoder, &mut pic)
        };

        if encode_res != NV_ENC_SUCCESS {
            unsafe {
                let unmap_fn: PfnUnmapInputResource = fn_at(&self.fns, FN_OFF_UNMAP_INPUT_RESOURCE);
                let _ = unmap_fn(self.encoder, mapped_res);
            }
            bail!("nvEncEncodePicture failed with status {encode_res}");
        }

        // Lock bitstream, copy ONLY the compressed H.264/HEVC packet bytes to RAM.
        let mut lock = NV_ENC_LOCK_BITSTREAM::default();
        write_u32(&mut lock.raw, 0, NV_ENC_LOCK_BITSTREAM_VER);
        write_ptr(&mut lock.raw, 8, self.bitstream_buf);

        let lock_res = unsafe {
            let lock_fn: PfnLockBitstream = fn_at(&self.fns, FN_OFF_LOCK_BITSTREAM);
            lock_fn(self.encoder, &mut lock)
        };

        let packet = if lock_res == NV_ENC_SUCCESS {
            let size = read_u32(&lock.raw, 36) as usize;
            let ptr: *const u8 = read_ptr(&lock.raw, 56);
            let pic_type = read_u32(&lock.raw, 64);
            let bytes = if !ptr.is_null() && size > 0 {
                unsafe { std::slice::from_raw_parts(ptr, size).to_vec() }
            } else {
                Vec::new()
            };
            unsafe {
                let unlock_fn: PfnUnlockBitstream = fn_at(&self.fns, FN_OFF_UNLOCK_BITSTREAM);
                let _ = unlock_fn(self.encoder, self.bitstream_buf);
            }
            Ok(EncodedPacket {
                bytes,
                is_idr: pic_type == NV_ENC_PIC_TYPE_IDR,
                _frame_idx: frame_idx,
            })
        } else {
            Err(anyhow::anyhow!(
                "nvEncLockBitstream failed with status {lock_res}"
            ))
        };

        unsafe {
            let unmap_fn: PfnUnmapInputResource = fn_at(&self.fns, FN_OFF_UNMAP_INPUT_RESOURCE);
            let _ = unmap_fn(self.encoder, mapped_res);
        }

        self.frame_idx = self.frame_idx.wrapping_add(1);
        packet
    }
}

impl Drop for NvencEncoder {
    fn drop(&mut self) {
        unsafe {
            if !self.encoder.is_null() {
                if !self.registered_tex.is_null() {
                    let unreg: PfnUnregisterResource = fn_at(&self.fns, FN_OFF_UNREGISTER_RESOURCE);
                    let s = unreg(self.encoder, self.registered_tex);
                    if s != NV_ENC_SUCCESS {
                        warn!("nvEncUnregisterResource returned {s}");
                    }
                    self.registered_tex = std::ptr::null_mut();
                }
                if !self.bitstream_buf.is_null() {
                    let destroy_bs: PfnDestroyBitstreamBuffer =
                        fn_at(&self.fns, FN_OFF_DESTROY_BITSTREAM_BUFFER);
                    let s = destroy_bs(self.encoder, self.bitstream_buf);
                    if s != NV_ENC_SUCCESS {
                        warn!("nvEncDestroyBitstreamBuffer returned {s}");
                    }
                    self.bitstream_buf = std::ptr::null_mut();
                }
                let destroy: PfnDestroyEncoder = fn_at(&self.fns, FN_OFF_DESTROY_ENCODER);
                let s = destroy(self.encoder);
                if s != NV_ENC_SUCCESS {
                    warn!("nvEncDestroyEncoder returned {s}");
                }
                self.encoder = std::ptr::null_mut();
                info!("NVENC session destroyed and 100% GPU encoder resources released");
            }
        }
    }
}
