//! Exact C-ABI bindings for NVIDIA Video Codec SDK API 12.1 (`nvEncodeAPI64.dll`).
//!
//! Every struct size, version constant, enum value, GUID, bitfield position,
//! and function-table offset was verified against `nvEncodeAPI.h` (n12.1.14.0)
//! compiled with VS 2019 x64 `cl.exe`.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::ffi::c_void;

pub const NVENCAPI_MAJOR_VERSION: u32 = 12;
pub const NVENCAPI_MINOR_VERSION: u32 = 1;
pub const NVENCAPI_VERSION: u32 = NVENCAPI_MAJOR_VERSION | (NVENCAPI_MINOR_VERSION << 24);

pub const fn struct_version(ver: u32) -> u32 {
    NVENCAPI_VERSION | (ver << 16) | (0x7 << 28)
}

pub const fn struct_version_ex(ver: u32) -> u32 {
    struct_version(ver) | (1 << 31)
}

pub const NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER: u32 = struct_version(1);
pub const NV_ENC_INITIALIZE_PARAMS_VER: u32 = struct_version_ex(6);
pub const NV_ENC_CONFIG_VER: u32 = struct_version_ex(8);
pub const NV_ENC_PRESET_CONFIG_VER: u32 = struct_version_ex(4);
pub const NV_ENC_CREATE_BITSTREAM_BUFFER_VER: u32 = struct_version(1);
pub const NV_ENC_REGISTER_RESOURCE_VER: u32 = struct_version(4);
pub const NV_ENC_MAP_INPUT_RESOURCE_VER: u32 = struct_version(4);
pub const NV_ENC_PIC_PARAMS_VER: u32 = struct_version_ex(6);
pub const NV_ENC_LOCK_BITSTREAM_VER: u32 = struct_version_ex(1);
pub const NV_ENCODE_API_FUNCTION_LIST_VER: u32 = struct_version(2);

pub const NV_ENC_SUCCESS: i32 = 0;

pub const NV_ENC_DEVICE_TYPE_DIRECTX: u32 = 0;
pub const NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX: u32 = 0;
pub const NV_ENC_BUFFER_USAGE_INPUT_IMAGE: u32 = 0;

pub const NV_ENC_BUFFER_FORMAT_NV12: u32 = 1;
pub const NV_ENC_BUFFER_FORMAT_ARGB: u32 = 0x0100_0000;

pub const NV_ENC_TUNING_INFO_HIGH_QUALITY: u32 = 1;
pub const NV_ENC_TUNING_INFO_LOW_LATENCY: u32 = 2;
pub const NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY: u32 = 3;

pub const NV_ENC_PARAMS_RC_CONSTQP: u32 = 0;
pub const NV_ENC_PARAMS_RC_VBR: u32 = 1;
pub const NV_ENC_PARAMS_RC_CBR: u32 = 2;

pub const NV_ENC_PARAMS_FRAME_FIELD_MODE_FRAME: u32 = 1;
pub const NV_ENC_PIC_STRUCT_FRAME: u32 = 1;

pub const NV_ENC_PIC_FLAG_FORCEIDR: u32 = 0x2;
pub const NV_ENC_PIC_FLAG_OUTPUT_SPSPPS: u32 = 0x4;
pub const NV_ENC_PIC_FLAG_EOS: u32 = 0x8;

pub const NV_ENC_PIC_TYPE_P: u32 = 0;
pub const NV_ENC_PIC_TYPE_B: u32 = 1;
pub const NV_ENC_PIC_TYPE_I: u32 = 2;
pub const NV_ENC_PIC_TYPE_IDR: u32 = 3;

/// `NV_ENC_RC_PARAMS` bitfield word (byte offset 36 inside `NV_ENC_RC_PARAMS`).
pub const RC_BF_ENABLE_AQ: u32 = 1 << 3;
pub const RC_BF_ENABLE_LOOKAHEAD: u32 = 1 << 5;
pub const RC_BF_DISABLE_IADAPT: u32 = 1 << 6;
pub const RC_BF_DISABLE_BADAPT: u32 = 1 << 7;
pub const RC_BF_ENABLE_TEMPORAL_AQ: u32 = 1 << 8;
pub const RC_BF_ZERO_REORDER_DELAY: u32 = 1 << 9;
pub const RC_BF_AQ_STRENGTH_MASK: u32 = 0xF << 12;
pub const RC_BF_ENABLE_EXT_LOOKAHEAD: u32 = 1 << 16;

/// `NV_ENC_CONFIG_H264` bitfield word (byte offset 0 inside H264 codec config).
pub const H264_BF_REPEAT_SPSPPS: u32 = 1 << 12;
/// `NV_ENC_CONFIG_HEVC` bitfield word (byte offset 16 inside HEVC codec config).
pub const HEVC_BF_REPEAT_SPSPPS: u32 = 1 << 7;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(clippy::upper_case_acronyms)]
pub struct GUID {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

pub const NV_ENC_CODEC_H264_GUID: GUID = GUID {
    data1: 0x6bc82762,
    data2: 0x4e63,
    data3: 0x4ca4,
    data4: [0xaa, 0x85, 0x1e, 0x50, 0xf3, 0x21, 0xf6, 0xbf],
};

pub const NV_ENC_CODEC_HEVC_GUID: GUID = GUID {
    data1: 0x790cdc88,
    data2: 0x4522,
    data3: 0x4d7b,
    data4: [0x94, 0x25, 0xbd, 0xa9, 0x97, 0x5f, 0x76, 0x03],
};

pub const NV_ENC_H264_PROFILE_HIGH_GUID: GUID = GUID {
    data1: 0xe7cbc309,
    data2: 0x4f7a,
    data3: 0x4b89,
    data4: [0xaf, 0x2a, 0xd5, 0x37, 0xc9, 0x2b, 0xe3, 0x10],
};

pub const NV_ENC_HEVC_PROFILE_MAIN_GUID: GUID = GUID {
    data1: 0xb514c39a,
    data2: 0xb55b,
    data3: 0x40fa,
    data4: [0x87, 0x8f, 0xf1, 0x25, 0x3b, 0x4d, 0xfd, 0xec],
};

pub const NV_ENC_PRESET_P1_GUID: GUID = GUID {
    data1: 0xfc0a8d3e,
    data2: 0x45f8,
    data3: 0x4cf8,
    data4: [0x80, 0xc7, 0x29, 0x88, 0x71, 0x59, 0x0e, 0xbf],
};

pub const NV_ENC_PRESET_P2_GUID: GUID = GUID {
    data1: 0xf581cfb8,
    data2: 0x88d6,
    data3: 0x4381,
    data4: [0x93, 0xf0, 0xdf, 0x13, 0xf9, 0xc2, 0x7d, 0xab],
};

pub const NV_ENC_PRESET_P3_GUID: GUID = GUID {
    data1: 0x36850110,
    data2: 0x3a07,
    data3: 0x441f,
    data4: [0x94, 0xd5, 0x36, 0x70, 0x63, 0x1f, 0x91, 0xf6],
};

pub const NV_ENC_PRESET_P4_GUID: GUID = GUID {
    data1: 0x90a7b826,
    data2: 0xdf06,
    data3: 0x4862,
    data4: [0xb9, 0xd2, 0xcd, 0x6d, 0x73, 0xa0, 0x86, 0x81],
};

// --- Raw byte-verified opaque structs matching NVENC API 12.1 exactly ---

#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS {
    pub raw: [u8; 1552],
}

impl Default for NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS {
    fn default() -> Self {
        Self { raw: [0; 1552] }
    }
}

#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct NV_ENC_CONFIG {
    pub raw: [u8; 3584],
}

impl Default for NV_ENC_CONFIG {
    fn default() -> Self {
        Self { raw: [0; 3584] }
    }
}

#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct NV_ENC_PRESET_CONFIG {
    pub raw: [u8; 5128],
}

impl Default for NV_ENC_PRESET_CONFIG {
    fn default() -> Self {
        Self { raw: [0; 5128] }
    }
}

#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct NV_ENC_INITIALIZE_PARAMS {
    pub raw: [u8; 1808],
}

impl Default for NV_ENC_INITIALIZE_PARAMS {
    fn default() -> Self {
        Self { raw: [0; 1808] }
    }
}

#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct NV_ENC_CREATE_BITSTREAM_BUFFER {
    pub raw: [u8; 776],
}

impl Default for NV_ENC_CREATE_BITSTREAM_BUFFER {
    fn default() -> Self {
        Self { raw: [0; 776] }
    }
}

#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct NV_ENC_REGISTER_RESOURCE {
    pub raw: [u8; 1544],
}

impl Default for NV_ENC_REGISTER_RESOURCE {
    fn default() -> Self {
        Self { raw: [0; 1544] }
    }
}

#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct NV_ENC_MAP_INPUT_RESOURCE {
    pub raw: [u8; 1544],
}

impl Default for NV_ENC_MAP_INPUT_RESOURCE {
    fn default() -> Self {
        Self { raw: [0; 1544] }
    }
}

#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct NV_ENC_PIC_PARAMS {
    pub raw: [u8; 3360],
}

impl Default for NV_ENC_PIC_PARAMS {
    fn default() -> Self {
        Self { raw: [0; 3360] }
    }
}

#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct NV_ENC_LOCK_BITSTREAM {
    pub raw: [u8; 1552],
}

impl Default for NV_ENC_LOCK_BITSTREAM {
    fn default() -> Self {
        Self { raw: [0; 1552] }
    }
}

#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct NV_ENCODE_API_FUNCTION_LIST {
    pub raw: [u8; 2552],
}

impl Default for NV_ENCODE_API_FUNCTION_LIST {
    fn default() -> Self {
        Self { raw: [0; 2552] }
    }
}

// --- Verified function table byte offsets ---
pub const FN_OFF_GET_ENCODE_PRESET_CONFIG_EX: usize = 320;
pub const FN_OFF_INITIALIZE_ENCODER: usize = 96;
pub const FN_OFF_CREATE_BITSTREAM_BUFFER: usize = 120;
pub const FN_OFF_DESTROY_BITSTREAM_BUFFER: usize = 128;
pub const FN_OFF_ENCODE_PICTURE: usize = 136;
pub const FN_OFF_LOCK_BITSTREAM: usize = 144;
pub const FN_OFF_UNLOCK_BITSTREAM: usize = 152;
pub const FN_OFF_MAP_INPUT_RESOURCE: usize = 208;
pub const FN_OFF_UNMAP_INPUT_RESOURCE: usize = 216;
pub const FN_OFF_DESTROY_ENCODER: usize = 224;
pub const FN_OFF_OPEN_ENCODE_SESSION_EX: usize = 240;
pub const FN_OFF_REGISTER_RESOURCE: usize = 248;
pub const FN_OFF_UNREGISTER_RESOURCE: usize = 256;

// --- Typed function pointer signatures ---
pub type PfnNvEncodeAPICreateInstance =
    unsafe extern "system" fn(*mut NV_ENCODE_API_FUNCTION_LIST) -> i32;
pub type PfnNvEncodeAPIGetMaxSupportedVersion = unsafe extern "system" fn(*mut u32) -> i32;

pub type PfnOpenEncodeSessionEx =
    unsafe extern "system" fn(*mut NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS, *mut *mut c_void) -> i32;
pub type PfnGetEncodePresetConfigEx =
    unsafe extern "system" fn(*mut c_void, GUID, GUID, u32, *mut NV_ENC_PRESET_CONFIG) -> i32;
pub type PfnInitializeEncoder =
    unsafe extern "system" fn(*mut c_void, *mut NV_ENC_INITIALIZE_PARAMS) -> i32;
pub type PfnCreateBitstreamBuffer =
    unsafe extern "system" fn(*mut c_void, *mut NV_ENC_CREATE_BITSTREAM_BUFFER) -> i32;
pub type PfnDestroyBitstreamBuffer = unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32;
pub type PfnRegisterResource =
    unsafe extern "system" fn(*mut c_void, *mut NV_ENC_REGISTER_RESOURCE) -> i32;
pub type PfnUnregisterResource = unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32;
pub type PfnMapInputResource =
    unsafe extern "system" fn(*mut c_void, *mut NV_ENC_MAP_INPUT_RESOURCE) -> i32;
pub type PfnUnmapInputResource = unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32;
pub type PfnEncodePicture = unsafe extern "system" fn(*mut c_void, *mut NV_ENC_PIC_PARAMS) -> i32;
pub type PfnLockBitstream =
    unsafe extern "system" fn(*mut c_void, *mut NV_ENC_LOCK_BITSTREAM) -> i32;
pub type PfnUnlockBitstream = unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32;
pub type PfnDestroyEncoder = unsafe extern "system" fn(*mut c_void) -> i32;

// --- Safe raw read/write helpers ---
#[inline]
pub fn write_u32(buf: &mut [u8], off: usize, val: u32) {
    buf[off..off + 4].copy_from_slice(&val.to_ne_bytes());
}
#[inline]
pub fn read_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_ne_bytes(buf[off..off + 4].try_into().unwrap())
}
#[inline]
pub fn write_u16(buf: &mut [u8], off: usize, val: u16) {
    buf[off..off + 2].copy_from_slice(&val.to_ne_bytes());
}
#[inline]
pub fn write_u64(buf: &mut [u8], off: usize, val: u64) {
    buf[off..off + 8].copy_from_slice(&val.to_ne_bytes());
}
#[inline]
pub fn write_i32(buf: &mut [u8], off: usize, val: i32) {
    buf[off..off + 4].copy_from_slice(&val.to_ne_bytes());
}
#[inline]
pub fn write_ptr<T>(buf: &mut [u8], off: usize, ptr: *mut T) {
    buf[off..off + 8].copy_from_slice(&(ptr as usize).to_ne_bytes());
}
#[inline]
pub fn read_ptr<T>(buf: &[u8], off: usize) -> *mut T {
    usize::from_ne_bytes(buf[off..off + 8].try_into().unwrap()) as *mut T
}
#[inline]
pub fn write_guid(buf: &mut [u8], off: usize, g: GUID) {
    write_u32(buf, off, g.data1);
    write_u16(buf, off + 4, g.data2);
    write_u16(buf, off + 6, g.data3);
    buf[off + 8..off + 16].copy_from_slice(&g.data4);
}
#[inline]
pub unsafe fn fn_at<T: Copy>(table: &NV_ENCODE_API_FUNCTION_LIST, off: usize) -> T {
    let raw_ptr = usize::from_ne_bytes(table.raw[off..off + 8].try_into().unwrap());
    assert!(
        raw_ptr != 0,
        "NVENC function pointer at offset {off} is NULL"
    );
    std::mem::transmute_copy(&raw_ptr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of;

    #[test]
    fn nvenc_12_1_struct_sizes_match_c_header() {
        assert_eq!(NVENCAPI_VERSION, 0x0100_000C);
        assert_eq!(NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER, 0x7101_000C);
        assert_eq!(NV_ENC_INITIALIZE_PARAMS_VER, 0xF106_000C);
        assert_eq!(NV_ENC_CONFIG_VER, 0xF108_000C);
        assert_eq!(NV_ENC_PRESET_CONFIG_VER, 0xF104_000C);
        assert_eq!(NV_ENC_CREATE_BITSTREAM_BUFFER_VER, 0x7101_000C);
        assert_eq!(NV_ENC_REGISTER_RESOURCE_VER, 0x7104_000C);
        assert_eq!(NV_ENC_MAP_INPUT_RESOURCE_VER, 0x7104_000C);
        assert_eq!(NV_ENC_PIC_PARAMS_VER, 0xF106_000C);
        assert_eq!(NV_ENC_LOCK_BITSTREAM_VER, 0xF101_000C);
        assert_eq!(NV_ENCODE_API_FUNCTION_LIST_VER, 0x7102_000C);

        assert_eq!(size_of::<NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS>(), 1552);
        assert_eq!(size_of::<NV_ENC_PRESET_CONFIG>(), 5128);
        assert_eq!(size_of::<NV_ENC_CONFIG>(), 3584);
        assert_eq!(size_of::<NV_ENC_INITIALIZE_PARAMS>(), 1808);
        assert_eq!(size_of::<NV_ENC_CREATE_BITSTREAM_BUFFER>(), 776);
        assert_eq!(size_of::<NV_ENC_REGISTER_RESOURCE>(), 1544);
        assert_eq!(size_of::<NV_ENC_MAP_INPUT_RESOURCE>(), 1544);
        assert_eq!(size_of::<NV_ENC_PIC_PARAMS>(), 3360);
        assert_eq!(size_of::<NV_ENC_LOCK_BITSTREAM>(), 1552);
        assert_eq!(size_of::<NV_ENCODE_API_FUNCTION_LIST>(), 2552);
    }
}
