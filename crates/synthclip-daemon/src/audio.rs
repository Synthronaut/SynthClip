//! Native Windows WASAPI audio capture (zero virtual cables):
//! - Loopback capture of default render device (Game + Discord)
//! - Microphone capture (respects live `mic_muted` flag from `Alt + Num 4`)
//!
//! Stores rolling `48 kHz` 16-bit stereo audio as compact Opus chunks on the
//! configured NVMe ring. Replay exports decode chunks for muxing; manual-session
//! lanes stream directly to Opus files until final MP4 export.

use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::mem::{size_of, ManuallyDrop};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tracing::{info, warn};
use windows::core::{implement, Interface, Ref};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, BLOB, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};
use windows::Win32::System::Variant::VT_BLOB;

const TARGET_RATE: u32 = 48_000;
const TARGET_CHANNELS: u16 = 2;
const BYTES_PER_FRAME: usize = 4; // 16-bit stereo (2 channels * 2 bytes)
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct PcmRing {
    directory: PathBuf,
    // Tuple size is logical uncompressed PCM bytes, so retention is time based
    // even when a closed chunk is stored as compressed Opus.
    chunks: VecDeque<(PathBuf, usize)>,
    writer: Option<BufWriter<File>>,
    active_path: PathBuf,
    active_bytes: usize,
    next_chunk: u64,
    total_bytes: usize,
    max_bytes: usize,
    chunk_bytes: usize,
    sample_rate: u32,
    compress_chunks: bool,
}

#[derive(Clone, Debug)]
pub struct SessionAudioPaths {
    pub game: PathBuf,
    pub discord: PathBuf,
    pub microphone: PathBuf,
    pub directory: PathBuf,
}

struct SessionOpus {
    path: PathBuf,
    child: Child,
    input: Option<ChildStdin>,
}

impl SessionOpus {
    fn create(path: PathBuf) -> Result<Self> {
        let ffmpeg = synthclip_common::find_ffmpeg()
            .ok_or_else(|| anyhow::anyhow!("ffmpeg.exe not found for manual-session audio"))?;
        let mut child = Command::new(ffmpeg)
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "s16le",
                "-ar",
                "48000",
                "-ac",
                "2",
                "-i",
                "pipe:0",
                "-c:a",
                "libopus",
                "-b:a",
                "32k",
                "-vbr",
                "on",
                "-application",
                "voip",
                "-f",
                "ogg",
            ])
            .arg(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let input = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("FFmpeg did not open its audio input"))?;
        Ok(Self {
            path,
            child,
            input: Some(input),
        })
    }

    fn append(&mut self, bytes: &[u8]) -> Result<()> {
        if !bytes.is_empty() {
            self.input
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("Manual-session audio encoder is closed"))?
                .write_all(bytes)?;
        }
        Ok(())
    }

    fn finish(mut self) -> Result<PathBuf> {
        self.input.take();
        let status = self.child.wait()?;
        if !status.success() {
            anyhow::bail!("FFmpeg failed to finalize manual-session Opus audio");
        }
        Ok(self.path.clone())
    }
}

impl Drop for SessionOpus {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            self.input.take();
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

struct SessionAudioCapture {
    paths: SessionAudioPaths,
    writers: [SessionOpus; 3],
}

struct AudioTrackSink {
    ring: Arc<Mutex<PcmRing>>,
    session: Arc<Mutex<Option<SessionAudioCapture>>>,
    track_index: usize,
}

impl SessionAudioCapture {
    fn create(directory: PathBuf) -> Result<Self> {
        fs::create_dir_all(&directory)?;
        let paths = SessionAudioPaths {
            game: directory.join("game.opus"),
            discord: directory.join("discord.opus"),
            microphone: directory.join("microphone.opus"),
            directory,
        };
        let writers = [
            SessionOpus::create(paths.game.clone())?,
            SessionOpus::create(paths.discord.clone())?,
            SessionOpus::create(paths.microphone.clone())?,
        ];
        Ok(Self { paths, writers })
    }

    fn finish(self) -> Result<SessionAudioPaths> {
        for writer in self.writers {
            writer.finish()?;
        }
        Ok(self.paths)
    }
}

fn append_session_audio(
    session: &Arc<Mutex<Option<SessionAudioCapture>>>,
    track_index: usize,
    bytes: &[u8],
) {
    if let Ok(mut guard) = session.lock() {
        if let Some(active) = guard.as_mut() {
            if let Some(writer) = active.writers.get_mut(track_index) {
                if let Err(error) = writer.append(bytes) {
                    warn!("Full-session audio write failed: {error}");
                }
            }
        }
    }
}

fn write_wav_header(writer: &mut impl Write, data_len: u32) -> Result<()> {
    writer.write_all(b"RIFF")?;
    writer.write_all(&(36u32.saturating_add(data_len)).to_le_bytes())?;
    writer.write_all(b"WAVEfmt ")?;
    writer.write_all(&16u32.to_le_bytes())?;
    writer.write_all(&1u16.to_le_bytes())?;
    writer.write_all(&TARGET_CHANNELS.to_le_bytes())?;
    writer.write_all(&TARGET_RATE.to_le_bytes())?;
    writer.write_all(&(TARGET_RATE * TARGET_CHANNELS as u32 * 2).to_le_bytes())?;
    writer.write_all(&(TARGET_CHANNELS * 2).to_le_bytes())?;
    writer.write_all(&16u16.to_le_bytes())?;
    writer.write_all(b"data")?;
    writer.write_all(&data_len.to_le_bytes())?;
    Ok(())
}

fn compress_pcm_chunk(path: &Path) -> Result<PathBuf> {
    let ffmpeg = synthclip_common::find_ffmpeg()
        .ok_or_else(|| anyhow::anyhow!("ffmpeg.exe not found for Opus ring compression"))?;
    let output = path.with_extension("opus");
    let result = Command::new(ffmpeg)
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "-y",
            "-loglevel",
            "error",
            "-f",
            "s16le",
            "-ar",
            "48000",
            "-ac",
            "2",
            "-i",
        ])
        .arg(path)
        .args([
            "-c:a",
            "libopus",
            "-b:a",
            "32k",
            "-vbr",
            "on",
            "-application",
            "voip",
        ])
        .arg(&output)
        .status()?;
    if !result.success() {
        let _ = fs::remove_file(&output);
        anyhow::bail!("FFmpeg failed to compress audio chunk {}", path.display());
    }
    fs::remove_file(path)?;
    Ok(output)
}

fn decode_opus_chunk(path: &Path, expected_bytes: usize) -> Result<Vec<u8>> {
    let ffmpeg = synthclip_common::find_ffmpeg()
        .ok_or_else(|| anyhow::anyhow!("ffmpeg.exe not found for Opus ring decoding"))?;
    let output = Command::new(ffmpeg)
        .creation_flags(CREATE_NO_WINDOW)
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-f", "s16le", "-ar", "48000", "-ac", "2", "pipe:1"])
        .output()?;
    if !output.status.success() {
        anyhow::bail!("FFmpeg failed to decode audio chunk {}", path.display());
    }
    let mut pcm = output.stdout;
    pcm.truncate(expected_bytes);
    if pcm.len() < expected_bytes {
        pcm.resize(expected_bytes, 0);
    }
    Ok(pcm)
}

impl PcmRing {
    pub fn new(
        seconds: u32,
        directory: PathBuf,
        preserve_existing: bool,
        compress_chunks: bool,
    ) -> Result<Self> {
        fs::create_dir_all(&directory)?;
        let mut compress_chunks = compress_chunks;
        if compress_chunks && synthclip_common::find_ffmpeg().is_none() {
            warn!("ffmpeg.exe is unavailable; audio ring will use uncompressed PCM");
            compress_chunks = false;
        }
        let active_path = directory.join("active.pcm");
        let mut chunks = VecDeque::new();
        let mut total_bytes = 0usize;
        let mut next_chunk = 0u64;
        if preserve_existing {
            let mut old_chunks: Vec<PathBuf> = fs::read_dir(&directory)?
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path != &active_path
                        && path
                            .extension()
                            .is_some_and(|ext| ext == "pcm" || ext == "opus")
                })
                .collect();
            next_chunk = old_chunks
                .iter()
                .filter_map(|path| path.file_stem()?.to_str()?.parse::<u64>().ok())
                .max()
                .map(|max| max.saturating_add(1))
                .unwrap_or(0);
            if active_path.exists() {
                let closed_path = directory.join(format!("{:016}.pcm", next_chunk));
                fs::rename(&active_path, &closed_path)?;
                next_chunk += 1;
                old_chunks.push(closed_path);
            }
            old_chunks.sort();
            for path in old_chunks {
                let file_size = fs::metadata(&path)?.len() as usize;
                if file_size == 0 {
                    let _ = fs::remove_file(path);
                    continue;
                }
                let mut logical_size = if path.extension().is_some_and(|ext| ext == "opus") {
                    5 * TARGET_RATE as usize * BYTES_PER_FRAME
                } else {
                    file_size
                };
                let stored_path = if compress_chunks
                    && file_size >= 5 * TARGET_RATE as usize * BYTES_PER_FRAME
                    && path.extension().is_some_and(|ext| ext == "pcm")
                {
                    match compress_pcm_chunk(&path) {
                        Ok(compressed) => compressed,
                        Err(error) => {
                            warn!(
                                "Opus ring compression unavailable; keeping PCM chunks: {error:#}"
                            );
                            compress_chunks = false;
                            path
                        }
                    }
                } else {
                    path
                };
                if stored_path.extension().is_some_and(|ext| ext == "opus") && logical_size == 0 {
                    logical_size = 5 * TARGET_RATE as usize * BYTES_PER_FRAME;
                }
                chunks.push_back((stored_path, logical_size));
                total_bytes = total_bytes.saturating_add(logical_size);
            }
        } else {
            for entry in fs::read_dir(&directory)? {
                let path = entry?.path();
                if path
                    .extension()
                    .is_some_and(|ext| ext == "pcm" || ext == "opus")
                {
                    fs::remove_file(path)?;
                }
            }
        }
        let writer = BufWriter::with_capacity(256 * 1024, File::create(&active_path)?);
        let mut ring = Self {
            directory,
            chunks,
            writer: Some(writer),
            active_path,
            active_bytes: 0,
            next_chunk,
            total_bytes,
            max_bytes: 0,
            chunk_bytes: 5 * TARGET_RATE as usize * BYTES_PER_FRAME,
            sample_rate: TARGET_RATE,
            compress_chunks,
        };
        ring.resize(seconds);
        Ok(ring)
    }

    pub fn push_bytes(&mut self, data: &[u8]) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        let mut offset = 0;
        while offset < data.len() {
            if self.active_bytes >= self.chunk_bytes {
                self.rotate_chunk()?;
            }
            let take = (self.chunk_bytes - self.active_bytes).min(data.len() - offset);
            self.writer
                .as_mut()
                .ok_or_else(|| {
                    anyhow::anyhow!("Audio ring writer is unavailable after a disk error")
                })?
                .write_all(&data[offset..offset + take])?;
            self.active_bytes += take;
            self.total_bytes += take;
            offset += take;
        }
        Ok(())
    }

    pub fn resize(&mut self, seconds: u32) {
        self.max_bytes = (seconds.max(1) as usize) * TARGET_RATE as usize * BYTES_PER_FRAME;
        self.prune_old_chunks();
    }

    /// Writes the trailing `duration_seconds` as a standard 16-bit stereo WAV file.
    pub fn dump_wav(&mut self, path: &Path, duration_seconds: f64) -> Result<bool> {
        let want_bytes =
            ((duration_seconds.max(1.0) * (self.sample_rate as f64)) as usize) * BYTES_PER_FRAME;
        self.writer
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Audio ring writer is unavailable after a disk error"))?
            .flush()?;
        let available = self.total_bytes;
        if available < self.sample_rate as usize * BYTES_PER_FRAME / 4 {
            return Ok(false);
        }
        let take = available.min(want_bytes) & !3; // keep frame alignment
        let mut skip = available - take;

        let mut writer = BufWriter::new(File::create(path)?);
        let data_len = take as u32;
        write_wav_header(&mut writer, data_len)?;
        for (chunk_path, chunk_len) in self
            .chunks
            .iter()
            .map(|chunk| (&chunk.0, &chunk.1))
            .chain(std::iter::once((&self.active_path, &self.active_bytes)))
        {
            if skip >= *chunk_len {
                skip -= *chunk_len;
                continue;
            }
            let local_start = skip;
            let copy_len = *chunk_len - local_start;
            if chunk_path.extension().is_some_and(|ext| ext == "opus") {
                let pcm = decode_opus_chunk(chunk_path, *chunk_len)?;
                writer.write_all(&pcm[local_start..local_start + copy_len])?;
            } else {
                let mut chunk = File::open(chunk_path)?;
                chunk.seek(SeekFrom::Start(local_start as u64))?;
                std::io::copy(&mut chunk.take(copy_len as u64), &mut writer)?;
            }
            skip = 0;
        }
        writer.flush()?;
        Ok(take > 0)
    }

    fn rotate_chunk(&mut self) -> Result<()> {
        if let Some(mut writer) = self.writer.take() {
            writer.flush()?;
        }
        let closed_path = self.directory.join(format!("{:016}.pcm", self.next_chunk));
        self.next_chunk += 1;
        fs::rename(&self.active_path, &closed_path)?;
        let logical_bytes = self.active_bytes;
        let stored_path = if self.compress_chunks {
            match compress_pcm_chunk(&closed_path) {
                Ok(compressed) => compressed,
                Err(error) => {
                    warn!("Opus audio ring compression failed; keeping PCM chunks: {error:#}");
                    self.compress_chunks = false;
                    closed_path
                }
            }
        } else {
            closed_path
        };
        self.chunks.push_back((stored_path, logical_bytes));
        self.active_bytes = 0;
        self.active_path = self.directory.join("active.pcm");
        self.writer = Some(BufWriter::with_capacity(
            256 * 1024,
            File::create(&self.active_path)?,
        ));
        self.prune_old_chunks();
        Ok(())
    }

    fn prune_old_chunks(&mut self) {
        while self.total_bytes > self.max_bytes && !self.chunks.is_empty() {
            if let Some((path, size)) = self.chunks.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(size);
                let _ = fs::remove_file(path);
            }
        }
    }
}

pub struct AudioCaptureManager {
    pub game_ring: Arc<Mutex<PcmRing>>,
    pub discord_ring: Arc<Mutex<PcmRing>>,
    pub mic_ring: Arc<Mutex<PcmRing>>,
    running: Arc<AtomicBool>,
    capture_active: Arc<AtomicBool>,
    session: Arc<Mutex<Option<SessionAudioCapture>>>,
    handles: Vec<JoinHandle<()>>,
}

impl AudioCaptureManager {
    pub fn start(
        buffer_seconds: u32,
        buffer_dir: PathBuf,
        mic_muted: Arc<AtomicBool>,
        game_pid: Arc<AtomicU32>,
        discord_pid: Arc<AtomicU32>,
    ) -> Result<Self> {
        let ring_s = buffer_seconds.clamp(1, 3600);
        let capture_active = Arc::new(AtomicBool::new(false));
        let game_ring = Arc::new(Mutex::new(PcmRing::new(
            ring_s,
            buffer_dir.join("game"),
            false,
            true,
        )?));
        let discord_ring = Arc::new(Mutex::new(PcmRing::new(
            ring_s,
            buffer_dir.join("discord"),
            false,
            true,
        )?));
        let mic_ring = Arc::new(Mutex::new(PcmRing::new(
            ring_s,
            buffer_dir.join("microphone"),
            false,
            true,
        )?));
        let running = Arc::new(AtomicBool::new(true));
        let session = Arc::new(Mutex::new(None));

        let mut handles = Vec::new();
        {
            let r = running.clone();
            let pid = game_pid.clone();
            let sink = AudioTrackSink {
                ring: game_ring.clone(),
                session: session.clone(),
                track_index: 0,
            };
            handles.push(
                thread::Builder::new()
                    .name("synthclip-audio-game".to_string())
                    .spawn(move || {
                        process_capture_loop("Game", pid, r, sink);
                    })
                    .expect("spawn game audio thread"),
            );
        }
        {
            let r = running.clone();
            let pid = discord_pid.clone();
            let sink = AudioTrackSink {
                ring: discord_ring.clone(),
                session: session.clone(),
                track_index: 1,
            };
            handles.push(
                thread::Builder::new()
                    .name("synthclip-audio-discord".to_string())
                    .spawn(move || {
                        process_capture_loop("Discord", pid, r, sink);
                    })
                    .expect("spawn Discord audio thread"),
            );
        }
        {
            let r = running.clone();
            let muted = mic_muted.clone();
            let active = capture_active.clone();
            let sink = AudioTrackSink {
                ring: mic_ring.clone(),
                session: session.clone(),
                track_index: 2,
            };
            handles.push(
                thread::Builder::new()
                    .name("synthclip-audio-mic".to_string())
                    .spawn(move || {
                        if let Err(e) = capture_loop(eCapture, false, r, muted, active, sink) {
                            warn!("WASAPI microphone capture stopped: {e}");
                        }
                    })
                    .expect("spawn mic audio thread"),
            );
        }
        Ok(Self {
            game_ring,
            discord_ring,
            mic_ring,
            running,
            capture_active,
            session,
            handles,
        })
    }

    pub fn dump_tracks(
        &self,
        game_wav: &Path,
        discord_wav: &Path,
        mic_wav: &Path,
        duration_s: f64,
    ) -> (bool, bool, bool) {
        let has_game = self
            .game_ring
            .lock()
            .ok()
            .and_then(|mut r| r.dump_wav(game_wav, duration_s).ok())
            .unwrap_or(false);
        let has_discord = self
            .discord_ring
            .lock()
            .ok()
            .and_then(|mut r| r.dump_wav(discord_wav, duration_s).ok())
            .unwrap_or(false);
        let has_mic = self
            .mic_ring
            .lock()
            .ok()
            .and_then(|mut r| r.dump_wav(mic_wav, duration_s).ok())
            .unwrap_or(false);
        (has_game, has_discord, has_mic)
    }

    pub fn resize_buffers(&self, seconds: u32) {
        for ring in [&self.game_ring, &self.discord_ring, &self.mic_ring] {
            if let Ok(mut ring) = ring.lock() {
                ring.resize(seconds.clamp(1, 3600));
            }
        }
    }

    pub fn set_capture_active(&self, active: bool) {
        self.capture_active.store(active, Ordering::Relaxed);
    }

    pub fn start_manual_session(&self, directory: PathBuf) -> Result<()> {
        let session = SessionAudioCapture::create(directory)?;
        let mut guard = self
            .session
            .lock()
            .map_err(|_| anyhow::anyhow!("Audio session lock poisoned"))?;
        if guard.is_some() {
            anyhow::bail!("A full-session recording is already active");
        }
        *guard = Some(session);
        Ok(())
    }

    pub fn finish_manual_session(&self) -> Result<Option<SessionAudioPaths>> {
        let session = self
            .session
            .lock()
            .map_err(|_| anyhow::anyhow!("Audio session lock poisoned"))?
            .take();
        session.map(SessionAudioCapture::finish).transpose()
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

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn compressed_ring_keeps_five_seconds_and_decodes_for_export() {
        if synthclip_common::find_ffmpeg().is_none() {
            eprintln!("Skipping Opus ring test because ffmpeg.exe is unavailable");
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "synthclip-opus-ring-{}",
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let chunk_bytes = 5 * TARGET_RATE as usize * BYTES_PER_FRAME;
        let mut ring = PcmRing::new(60, dir.clone(), false, true).unwrap();
        ring.push_bytes(&vec![0; chunk_bytes]).unwrap();
        ring.push_bytes(&[0; BYTES_PER_FRAME]).unwrap(); // rotates and compresses the full chunk

        let (compressed_path, logical_bytes) = ring.chunks.front().unwrap();
        assert_eq!(*logical_bytes, chunk_bytes);
        assert_eq!(
            compressed_path.extension().and_then(|ext| ext.to_str()),
            Some("opus")
        );
        assert!(fs::metadata(compressed_path).unwrap().len() < 100_000);

        let out = dir.join("roundtrip.wav");
        assert!(ring.dump_wav(&out, 5.0).unwrap());
        assert_eq!(fs::metadata(out).unwrap().len(), (chunk_bytes + 44) as u64);
        drop(ring);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn manual_session_audio_streams_directly_to_opus() {
        if synthclip_common::find_ffmpeg().is_none() {
            eprintln!("Skipping session Opus test because ffmpeg.exe is unavailable");
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "synthclip-opus-session-{}",
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let pcm = vec![0; 5 * TARGET_RATE as usize * BYTES_PER_FRAME];
        let mut session = SessionAudioCapture::create(dir.clone()).unwrap();
        for writer in &mut session.writers {
            writer.append(&pcm).unwrap();
        }
        let paths = session.finish().unwrap();
        for path in [&paths.game, &paths.discord, &paths.microphone] {
            assert_eq!(path.extension().and_then(|ext| ext.to_str()), Some("opus"));
            assert!(fs::metadata(path).unwrap().len() < 100_000);
            assert_eq!(decode_opus_chunk(path, pcm.len()).unwrap().len(), pcm.len());
        }
        fs::remove_dir_all(dir).unwrap();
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

/// Opens Windows 10+ application loopback for one process tree. This is the
/// important distinction from endpoint loopback: Game and Discord become real
/// independent streams instead of one mixed desktop stream.
fn open_process_loopback_client(process_id: u32) -> Result<IAudioClient> {
    unsafe {
        let activation = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: process_id,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };
        let mut prop = PROPVARIANT::default();
        prop.Anonymous = PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                        pBlobData: (&activation as *const AUDIOCLIENT_ACTIVATION_PARAMS)
                            .cast_mut()
                            .cast(),
                    },
                },
            }),
        };
        let prop = ManuallyDrop::new(prop);
        let (completed_tx, completed_rx) = mpsc::channel();
        let handler: IActivateAudioInterfaceCompletionHandler =
            ProcessLoopbackActivation { completed_tx }.into();
        let operation = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*prop as *const _),
            &handler,
        )
        .context("ActivateAudioInterfaceAsync(process loopback)")?;

        completed_rx
            .recv_timeout(Duration::from_secs(5))
            .context("process loopback activation timed out")?;

        let mut activation_result = windows::core::HRESULT(0);
        let mut activated_interface = None;
        operation
            .GetActivateResult(&mut activation_result, &mut activated_interface)
            .context("IActivateAudioInterfaceAsyncOperation::GetActivateResult")?;
        activation_result
            .ok()
            .context("process loopback activation failed")?;
        activated_interface
            .ok_or_else(|| anyhow::anyhow!("process loopback returned no audio interface"))?
            .cast::<IAudioClient>()
            .context("process loopback interface is not IAudioClient")
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct ProcessLoopbackActivation {
    completed_tx: mpsc::Sender<()>,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for ProcessLoopbackActivation_Impl {
    fn ActivateCompleted(
        &self,
        _operation: Ref<'_, IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let _ = self.completed_tx.send(());
        Ok(())
    }
}

fn process_capture_loop(
    label: &'static str,
    pid_ref: Arc<AtomicU32>,
    running: Arc<AtomicBool>,
    sink: AudioTrackSink,
) {
    unsafe {
        let result = CoInitializeEx(None, COINIT_MULTITHREADED);
        if result.is_err() {
            warn!("WASAPI {label} COM initialization failed: {result}");
            return;
        }
    }
    info!("WASAPI {label} process capture thread initialized");
    while running.load(Ordering::Relaxed) {
        let pid = pid_ref.load(Ordering::Relaxed);
        if pid == 0 {
            thread::sleep(Duration::from_millis(250));
            continue;
        }
        info!("WASAPI {label} opening process loopback for pid={pid}");
        match open_process_loopback_client(pid).and_then(|client| {
            capture_client_loop(
                client,
                running.clone(),
                pid_ref.clone(),
                pid,
                label,
                AudioTrackSink {
                    ring: sink.ring.clone(),
                    session: sink.session.clone(),
                    track_index: sink.track_index,
                },
            )
        }) {
            Ok(()) => {}
            Err(e) => warn!("WASAPI {label} process loopback stopped: {e:#}"),
        }
        thread::sleep(Duration::from_millis(100));
    }
    unsafe { CoUninitialize() };
}

fn capture_client_loop(
    client: IAudioClient,
    running: Arc<AtomicBool>,
    pid_ref: Arc<AtomicU32>,
    target_pid: u32,
    label: &'static str,
    sink: AudioTrackSink,
) -> Result<()> {
    unsafe {
        // The process-loopback virtual endpoint does not implement GetMixFormat.
        // Microsoft’s application-loopback sample initializes it as 48 kHz float stereo.
        let fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: TARGET_CHANNELS,
            nSamplesPerSec: TARGET_RATE,
            nAvgBytesPerSec: TARGET_RATE * TARGET_CHANNELS as u32 * 4,
            nBlockAlign: TARGET_CHANNELS * 4,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let channels = fmt.nChannels as usize;
        let bits = fmt.wBitsPerSample;
        let is_float = true;
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                1_000_000,
                0,
                &fmt,
                None,
            )
            .context("IAudioClient::Initialize(process loopback)")?;
        info!("WASAPI {label} process loopback client initialized");
        let capture_client: IAudioCaptureClient = client
            .GetService()
            .context("GetService(IAudioCaptureClient)")?;
        client
            .Start()
            .context("IAudioClient::Start(process loopback)")?;
        info!("WASAPI {label} process loopback active (pid={target_pid}, {channels}ch, {bits}-bit, float={is_float})");

        let mut scratch = Vec::with_capacity(16 * 1024);
        while running.load(Ordering::Relaxed) && pid_ref.load(Ordering::Relaxed) == target_pid {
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
                        if (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0
                            || data_ptr.is_null()
                        {
                            scratch.clear();
                            scratch.resize(n * BYTES_PER_FRAME, 0);
                        } else {
                            let byte_count = n * fmt.nBlockAlign as usize;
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
                        if let Ok(mut guard) = sink.ring.lock() {
                            if let Err(error) = guard.push_bytes(&scratch) {
                                warn!("WASAPI {label} audio ring write failed: {error}");
                            }
                        }
                        append_session_audio(&sink.session, sink.track_index, &scratch);
                    }
                    let _ = capture_client.ReleaseBuffer(num_frames);
                }
                packet_len = capture_client.GetNextPacketSize().unwrap_or(0);
            }
        }
        let _ = client.Stop();
        Ok(())
    }
}

fn capture_loop(
    data_flow: EDataFlow,
    is_loopback: bool,
    running: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    capture_active: Arc<AtomicBool>,
    sink: AudioTrackSink,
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
            let capture_client: IAudioCaptureClient = client
                .GetService()
                .context("GetService(IAudioCaptureClient)")?;
            CoTaskMemFree(Some(pwfx as *const _));

            client.Start().context("IAudioClient::Start")?;
            let label = if is_loopback {
                "WASAPI Desktop/Discord Loopback"
            } else {
                "WASAPI Microphone"
            };
            info!(
                "{label} active ({}ch, {bits}-bit, float={is_float})",
                channels
            );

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
                        if n > 0 && capture_active.load(Ordering::Relaxed) {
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
                            if let Ok(mut guard) = sink.ring.lock() {
                                if let Err(error) = guard.push_bytes(&scratch) {
                                    warn!("WASAPI audio ring write failed: {error}");
                                }
                            }
                            append_session_audio(&sink.session, sink.track_index, &scratch);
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
