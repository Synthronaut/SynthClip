//! Native Windows WASAPI audio capture (zero virtual cables):
//! - Loopback capture of default render device (Game + Discord)
//! - Microphone capture (respects live `mic_muted` flag from `Alt + Num 4`)
//!
//! Stores rolling `48 kHz` 16-bit stereo PCM chunks in bounded RAM rings and
//! exports clean WAV files for FFmpeg multi-track muxing into saved `.mp4` clips.

use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tracing::{info, warn};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};

const TARGET_RATE: u32 = 48_000;
const TARGET_CHANNELS: u16 = 2;
const BYTES_PER_FRAME: usize = 4; // 16-bit stereo (2 channels * 2 bytes)

pub struct PcmRing {
    buf: VecDeque<u8>,
    max_bytes: usize,
    sample_rate: u32,
    channels: u16,
}

impl PcmRing {
    pub fn new(seconds: u32) -> Self {
        let max_bytes =
            (seconds.max(10) as usize) * (TARGET_RATE as usize) * BYTES_PER_FRAME;
        Self {
            buf: VecDeque::with_capacity(max_bytes.min(32 * 1024 * 1024)),
            max_bytes,
            sample_rate: TARGET_RATE,
            channels: TARGET_CHANNELS,
        }
    }

    pub fn push_bytes(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let overflow = (self.buf.len() + data.len()).saturating_sub(self.max_bytes);
        if overflow > 0 {
            let drain_n = overflow.min(self.buf.len());
            self.buf.drain(..drain_n);
        }
        self.buf.extend(data.iter().copied());
    }

    /// Writes the trailing `duration_seconds` as a standard 16-bit stereo WAV file.
    pub fn dump_wav(&self, path: &Path, duration_seconds: f64) -> Result<bool> {
        let want_bytes = ((duration_seconds.max(1.0) * (self.sample_rate as f64)) as usize)
            * BYTES_PER_FRAME;
        let available = self.buf.len();
        if available < self.sample_rate as usize * BYTES_PER_FRAME / 4 {
            return Ok(false);
        }
        let take = available.min(want_bytes) & !3; // keep frame alignment
        let start = available - take;

        let mut writer = BufWriter::new(File::create(path)?);
        let byte_rate = self.sample_rate * (self.channels as u32) * 2;
        let block_align = self.channels * 2;
        let data_len = take as u32;
        let riff_len = 36u32.saturating_add(data_len);

        writer.write_all(b"RIFF")?;
        writer.write_all(&riff_len.to_le_bytes())?;
        writer.write_all(b"WAVE")?;
        writer.write_all(b"fmt ")?;
        writer.write_all(&16u32.to_le_bytes())?;
        writer.write_all(&1u16.to_le_bytes())?; // PCM
        writer.write_all(&self.channels.to_le_bytes())?;
        writer.write_all(&self.sample_rate.to_le_bytes())?;
        writer.write_all(&byte_rate.to_le_bytes())?;
        writer.write_all(&block_align.to_le_bytes())?;
        writer.write_all(&16u16.to_le_bytes())?;
        writer.write_all(b"data")?;
        writer.write_all(&data_len.to_le_bytes())?;

        let (s1, s2) = self.buf.as_slices();
        let combined = if start < s1.len() {
            let p1 = &s1[start..];
            writer.write_all(p1)?;
            let rem = take.saturating_sub(p1.len());
            if rem > 0 {
                writer.write_all(&s2[..rem.min(s2.len())])?;
            }
            p1.len() + rem
        } else {
            let s2_start = start - s1.len();
            let p2 = &s2[s2_start..s2_start + take.min(s2.len() - s2_start)];
            writer.write_all(p2)?;
            p2.len()
        };
        writer.flush()?;
        Ok(combined > 0)
    }
}

pub struct AudioCaptureManager {
    pub desktop_ring: Arc<Mutex<PcmRing>>,
    pub mic_ring: Arc<Mutex<PcmRing>>,
    pub mic_muted: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    handles: Vec<JoinHandle<()>>,
}

impl AudioCaptureManager {
    pub fn start(buffer_seconds: u32, mic_muted: Arc<AtomicBool>) -> Self {
        // Keep desktop & mic rings aligned with the replay window (capped at 10 min in RAM).
        let ring_s = buffer_seconds.clamp(15, 600);
        let desktop_ring = Arc::new(Mutex::new(PcmRing::new(ring_s)));
        let mic_ring = Arc::new(Mutex::new(PcmRing::new(ring_s)));
        let running = Arc::new(AtomicBool::new(true));

        let mut handles = Vec::new();
        {
            let r = running.clone();
            let ring = desktop_ring.clone();
            let muted = Arc::new(AtomicBool::new(false));
            handles.push(
                thread::Builder::new()
                    .name("synthclip-audio-desktop".to_string())
                    .spawn(move || {
                        if let Err(e) = capture_loop(eRender, true, r, ring, muted) {
                            warn!("WASAPI desktop loopback stopped: {e}");
                        }
                    })
                    .expect("spawn desktop audio thread"),
            );
        }
        {
            let r = running.clone();
            let ring = mic_ring.clone();
            let muted = mic_muted.clone();
            handles.push(
                thread::Builder::new()
                    .name("synthclip-audio-mic".to_string())
                    .spawn(move || {
                        if let Err(e) = capture_loop(eCapture, false, r, ring, muted) {
                            warn!("WASAPI microphone capture stopped: {e}");
                        }
                    })
                    .expect("spawn mic audio thread"),
            );
        }

        Self {
            desktop_ring,
            mic_ring,
            mic_muted,
            running,
            handles,
        }
    }

    pub fn dump_tracks(&self, desktop_wav: &Path, mic_wav: &Path, duration_s: f64) -> (bool, bool) {
        let has_desktop = self
            .desktop_ring
            .lock()
            .ok()
            .and_then(|r| r.dump_wav(desktop_wav, duration_s).ok())
            .unwrap_or(false);
        let has_mic = self
            .mic_ring
            .lock()
            .ok()
            .and_then(|r| r.dump_wav(mic_wav, duration_s).ok())
            .unwrap_or(false);
        (has_desktop, has_mic)
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}

impl Drop for AudioCaptureManager {
    fn drop(&mut self) {
        self.stop();
    }
}

fn convert_to_s16_stereo(
    raw: &[u8],
    frames: usize,
    channels: usize,
    bits: u16,
    is_float: bool,
    muted: bool,
    out: &mut Vec<u8>,
) {
    out.clear();
    out.reserve(frames * BYTES_PER_FRAME);
    if muted {
        out.resize(frames * BYTES_PER_FRAME, 0);
        return;
    }

    let bytes_per_sample = (bits / 8) as usize;
    let frame_stride = channels * bytes_per_sample;
    for f in 0..frames {
        let base = f * frame_stride;
        if base + frame_stride > raw.len() {
            break;
        }
        let read_ch = |ch: usize| -> i16 {
            let off = base + ch.min(channels - 1) * bytes_per_sample;
            if is_float && bits == 32 {
                let v = f32::from_le_bytes(raw[off..off + 4].try_into().unwrap());
                (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16
            } else if bits == 16 {
                i16::from_le_bytes(raw[off..off + 2].try_into().unwrap())
            } else {
                0
            }
        };
        let l = read_ch(0);
        let r = if channels >= 2 { read_ch(1) } else { l };
        out.extend_from_slice(&l.to_le_bytes());
        out.extend_from_slice(&r.to_le_bytes());
    }
}

fn capture_loop(
    data_flow: EDataFlow,
    is_loopback: bool,
    running: Arc<AtomicBool>,
    ring: Arc<Mutex<PcmRing>>,
    muted: Arc<AtomicBool>,
) -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let res = (|| -> Result<()> {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .context("CoCreateInstance(MMDeviceEnumerator)")?;
            let device = enumerator
                .GetDefaultAudioEndpoint(data_flow, eConsole)
                .context("GetDefaultAudioEndpoint")?;
            let client: IAudioClient = device
                .Activate(CLSCTX_ALL, None)
                .context("Activate(IAudioClient)")?;
            let pwfx = client.GetMixFormat().context("GetMixFormat")?;
            let fmt = *pwfx;
            let channels = fmt.nChannels as usize;
            let bits = fmt.wBitsPerSample;
            let is_float = fmt.wFormatTag == 3 /* WAVE_FORMAT_IEEE_FLOAT */
                || (fmt.wFormatTag == 0xFFFE /* WAVE_FORMAT_EXTENSIBLE */ && bits == 32);

            let stream_flags = if is_loopback {
                AUDCLNT_STREAMFLAGS_LOOPBACK
            } else {
                0
            };
            // 100 ms ring buffer (in 100-ns units)
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    stream_flags,
                    1_000_000,
                    0,
                    pwfx,
                    None,
                )
                .context("IAudioClient::Initialize")?;
            let capture_client: IAudioCaptureClient =
                client.GetService().context("GetService(IAudioCaptureClient)")?;
            CoTaskMemFree(Some(pwfx as *const _));

            client.Start().context("IAudioClient::Start")?;
            let label = if is_loopback {
                "WASAPI Desktop/Discord Loopback"
            } else {
                "WASAPI Microphone"
            };
            info!("{label} active ({}ch, {bits}-bit, float={is_float})", channels);

            let mut scratch = Vec::with_capacity(16 * 1024);
            while running.load(Ordering::Relaxed) {
                let mut packet_len = capture_client.GetNextPacketSize().unwrap_or(0);
                if packet_len == 0 {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                while packet_len > 0 && running.load(Ordering::Relaxed) {
                    let mut data_ptr = std::ptr::null_mut();
                    let mut num_frames = 0u32;
                    let mut flags = 0u32;
                    if capture_client
                        .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                        .is_ok()
                    {
                        let n = num_frames as usize;
                        if n > 0 {
                            let is_silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0
                                || muted.load(Ordering::Relaxed);
                            if is_silent || data_ptr.is_null() {
                                scratch.clear();
                                scratch.resize(n * BYTES_PER_FRAME, 0);
                            } else {
                                let byte_count = n * channels * (bits / 8) as usize;
                                let raw = std::slice::from_raw_parts(data_ptr, byte_count);
                                convert_to_s16_stereo(
                                    raw,
                                    n,
                                    channels,
                                    bits,
                                    is_float,
                                    false,
                                    &mut scratch,
                                );
                            }
                            if let Ok(mut guard) = ring.lock() {
                                guard.push_bytes(&scratch);
                            }
                        }
                        let _ = capture_client.ReleaseBuffer(num_frames);
                    }
                    packet_len = capture_client.GetNextPacketSize().unwrap_or(0);
                }
            }
            let _ = client.Stop();
            Ok(())
        })();
        CoUninitialize();
        res
    }
}
