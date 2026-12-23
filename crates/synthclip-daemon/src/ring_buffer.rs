//! 5-second segmented disk ring buffer on NVMe #2 with crash-orphan recovery,
//! pending bookmarks/tags, telemetry sidecar flush, and instant FFmpeg MP4 remux.

use crate::audio::{AudioCaptureManager, SessionAudioPaths};
use anyhow::{bail, Context, Result};
use chrono::Utc;
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use synthclip_common::{
    find_ffmpeg, ClipMarker, ClipMeta, Codec, NvencPreset, SegmentMeta, TelemetrySample, TrackMeta,
};
use tracing::{info, warn};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct RingBuffer {
    active_dir: PathBuf,
    orphan_dir: PathBuf,
    clips_dir: PathBuf,
    codec: Codec,
    preset: NvencPreset,
    width: u32,
    height: u32,
    fps: u32,
    bitrate_kbps: u32,
    segment_seconds: u32,
    max_window_seconds: u32,

    next_index: u64,
    segments: VecDeque<SegmentMeta>,
    manual_start_index: Option<u64>,
    current_writer: Option<BufWriter<File>>,
    current_file: String,
    current_frames: u64,
    current_bytes: u64,
    frames_per_segment: u64,

    pub orphaned_count: usize,
    pending_bookmarks: Vec<(f64, String)>,
    pending_tags: Vec<(f64, String, String)>,
    telemetry_ring: VecDeque<(f64, TelemetrySample)>,
    session_elapsed_s: f64,
}

fn safe_game_folder(raw: &str) -> String {
    let cleaned = raw
        .chars()
        .map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c })
        .collect::<String>()
        .trim()
        .trim_matches('.')
        .to_string();
    if cleaned.is_empty() {
        "Other Recordings".to_string()
    } else {
        cleaned
    }
}

impl RingBuffer {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        buffer_dir: &Path,
        clips_dir: &Path,
        codec: Codec,
        preset: NvencPreset,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        segment_seconds: u32,
        max_window_seconds: u32,
    ) -> Result<Self> {
        let active_dir = buffer_dir.join("active");
        let orphan_dir = buffer_dir.join("orphaned");
        fs::create_dir_all(&active_dir)
            .with_context(|| format!("Failed to create buffer dir {}", active_dir.display()))?;
        fs::create_dir_all(&orphan_dir)?;
        fs::create_dir_all(clips_dir)
            .with_context(|| format!("Failed to create clips dir {}", clips_dir.display()))?;

        // Move any orphaned chunks from a prior crash/reboot into `orphaned/` so the user
        // can choose Save or Discard inside SynthClip UI instead of losing them.
        let existing: Vec<_> = fs::read_dir(&active_dir)?
            .filter_map(|e| e.ok())
            .filter(|e| is_valid_segment(&e.path()))
            .collect();
        if !existing.is_empty() {
            let stamp = Utc::now().format("%Y%m%d_%H%M%S");
            let batch_dir = orphan_dir.join(format!("crash_{stamp}"));
            let _ = fs::create_dir_all(&batch_dir);
            for entry in &existing {
                let target = batch_dir.join(entry.file_name());
                let _ = fs::rename(entry.path(), target);
            }
            warn!(
                "Preserved {} orphaned segment(s) from previous session in {} for recovery",
                existing.len(),
                batch_dir.display()
            );
        }

        let orphaned_count = count_orphaned_segments(&orphan_dir);
        let frames_per_segment = (fps.max(1) as u64) * (segment_seconds.max(1) as u64);

        info!(
            "Ring buffer active at {} ({}s segments, {}s rolling window, {} orphaned)",
            active_dir.display(),
            segment_seconds,
            max_window_seconds,
            orphaned_count
        );

        Ok(Self {
            active_dir,
            orphan_dir,
            clips_dir: clips_dir.to_path_buf(),
            codec,
            preset,
            width,
            height,
            fps,
            bitrate_kbps,
            segment_seconds: segment_seconds.max(1),
            max_window_seconds: max_window_seconds.max(segment_seconds.max(1)),
            next_index: 1,
            segments: VecDeque::new(),
            manual_start_index: None,
            current_writer: None,
            current_file: String::new(),
            current_frames: 0,
            current_bytes: 0,
            frames_per_segment,
            orphaned_count,
            pending_bookmarks: Vec::new(),
            pending_tags: Vec::new(),
            telemetry_ring: VecDeque::new(),
            session_elapsed_s: 0.0,
        })
    }

    pub fn needs_new_segment(&self) -> bool {
        self.current_writer.is_none() || self.current_frames >= self.frames_per_segment
    }

    pub fn write_packet(&mut self, bytes: &[u8], is_idr: bool) -> Result<()> {
        if self.current_writer.is_none()
            || (is_idr && self.current_frames >= self.frames_per_segment)
        {
            self.rotate_segment()?;
        }
        if let Some(writer) = self.current_writer.as_mut() {
            writer.write_all(bytes)?;
            self.current_bytes += bytes.len() as u64;
            self.current_frames += 1;
            self.session_elapsed_s += 1.0 / (self.fps.max(1) as f64);
        }
        Ok(())
    }

    pub fn push_telemetry(&mut self, sample: TelemetrySample) {
        let now_s = self.session_elapsed_s;
        self.telemetry_ring.push_back((now_s, sample));
        let keep_s = (self.max_window_seconds as f64) + 15.0;
        while let Some((t, _)) = self.telemetry_ring.front() {
            if now_s - *t > keep_s {
                self.telemetry_ring.pop_front();
            } else {
                break;
            }
        }
    }

    pub fn drop_bookmark(&mut self, note: &str) {
        self.pending_bookmarks
            .push((self.session_elapsed_s, note.to_string()));
        self.prune_markers();
    }

    pub fn tag_hardware_issue(&mut self, note: &str) {
        self.pending_tags.push((
            self.session_elapsed_s,
            "hardware_issue".to_string(),
            note.to_string(),
        ));
        self.prune_markers();
    }

    pub fn tag_game_crash(&mut self, exit_code: u32) {
        let marker_time = (self.session_elapsed_s - 10.0).max(0.0);
        self.pending_tags.push((
            marker_time,
            "crash".to_string(),
            format!(
                "Game process exited with code {exit_code}; final 10 seconds flagged for review"
            ),
        ));
        self.prune_markers();
    }

    fn prune_markers(&mut self) {
        let min_s = (self.session_elapsed_s - self.max_window_seconds as f64).max(0.0);
        self.pending_bookmarks.retain(|(t, _)| *t >= min_s);
        self.pending_tags.retain(|(t, _, _)| *t >= min_s);
    }

    pub fn pending_bookmark_count(&self) -> usize {
        self.pending_bookmarks.len()
    }

    pub fn pending_tag_count(&self) -> usize {
        self.pending_tags
            .iter()
            .filter(|(_, kind, _)| kind == "hardware_issue")
            .count()
    }

    fn rotate_segment(&mut self) -> Result<()> {
        self.finalize_current_segment()?;
        let idx = self.next_index;
        self.next_index += 1;
        let file_name = format!("seg_{idx:06}.{}", self.codec.extension());
        let path = self.active_dir.join(&file_name);
        let file = File::create(&path)
            .with_context(|| format!("Failed to create segment {}", path.display()))?;
        self.current_writer = Some(BufWriter::with_capacity(256 * 1024, file));
        self.current_file = file_name;
        self.current_frames = 0;
        self.current_bytes = 0;
        Ok(())
    }

    fn finalize_current_segment(&mut self) -> Result<()> {
        if let Some(mut writer) = self.current_writer.take() {
            writer.flush()?;
            drop(writer);
            if self.current_frames > 0 && self.current_bytes > 0 {
                let meta = SegmentMeta {
                    index: self.next_index - 1,
                    file_name: std::mem::take(&mut self.current_file),
                    created_at: Utc::now(),
                    duration_seconds: self.current_frames as f64 / (self.fps.max(1) as f64),
                    frame_count: self.current_frames,
                    byte_size: self.current_bytes,
                };
                self.segments.push_back(meta);
                self.prune_old();
            } else {
                let _ = fs::remove_file(self.active_dir.join(&self.current_file));
                self.current_file.clear();
            }
            self.current_frames = 0;
            self.current_bytes = 0;
        }
        Ok(())
    }

    fn prune_old(&mut self) {
        if self.manual_start_index.is_some() {
            return;
        }
        let mut total_dur: f64 = self.segments.iter().map(|s| s.duration_seconds).sum();
        let max_dur = self.max_window_seconds as f64;
        while total_dur > max_dur && self.segments.len() > 1 {
            if let Some(old) = self.segments.pop_front() {
                total_dur -= old.duration_seconds;
                let _ = fs::remove_file(self.active_dir.join(&old.file_name));
            }
        }
    }

    pub fn set_max_window_seconds(&mut self, seconds: u32) {
        self.max_window_seconds = seconds.max(self.segment_seconds);
        self.prune_old();
    }

    pub fn clear_replay_buffer(&mut self) {
        let _ = self.finalize_current_segment();
        while let Some(segment) = self.segments.pop_front() {
            let _ = fs::remove_file(self.active_dir.join(segment.file_name));
        }
        self.pending_bookmarks.clear();
        self.pending_tags.clear();
        self.telemetry_ring.clear();
    }

    pub fn start_manual_recording(&mut self) -> Result<()> {
        if self.manual_start_index.is_some() {
            return Ok(());
        }
        self.finalize_current_segment()?;
        self.manual_start_index = Some(self.next_index);
        Ok(())
    }

    pub fn finish_manual_recording(
        &mut self,
        game: Option<String>,
        audio: Option<&AudioCaptureManager>,
        session_audio: Option<&SessionAudioPaths>,
    ) -> Result<PathBuf> {
        let start_index = self
            .manual_start_index
            .ok_or_else(|| anyhow::anyhow!("No full-session recording is active"))?;
        self.finalize_current_segment()?;
        let result = self.save_replay_from_segments(game, audio, Some(start_index), session_audio);
        self.manual_start_index = None;
        self.prune_old();
        result
    }

    /// Stitches rolling buffer into `<clips_dir>/<id>/<id>.mp4` (via FFmpeg fast-remux
    /// with optional independent desktop & mic audio tracks) + `.meta.json` + `.telemetry.jsonl`.
    pub fn save_replay(
        &mut self,
        game: Option<String>,
        audio: Option<&crate::audio::AudioCaptureManager>,
    ) -> Result<PathBuf> {
        self.save_replay_from_segments(game, audio, None, None)
    }

    fn save_replay_from_segments(
        &mut self,
        game: Option<String>,
        audio: Option<&AudioCaptureManager>,
        start_index: Option<u64>,
        session_audio: Option<&SessionAudioPaths>,
    ) -> Result<PathBuf> {
        self.finalize_current_segment()?;
        if !self
            .segments
            .iter()
            .any(|seg| start_index.is_none_or(|start| seg.index >= start))
        {
            bail!("No recorded segments available to save yet");
        }

        let clip_id = format!("clip_{}", Utc::now().format("%Y%m%d_%H%M%S"));
        let game_folder = safe_game_folder(game.as_deref().unwrap_or("Other Recordings"));
        let clip_dir = self.clips_dir.join(&game_folder).join(&clip_id);
        fs::create_dir_all(&clip_dir)?;

        let raw_file = format!("{clip_id}.{}", self.codec.extension());
        let raw_path = clip_dir.join(&raw_file);
        let mut out_writer = BufWriter::with_capacity(1024 * 1024, File::create(&raw_path)?);

        let mut total_duration = 0.0;
        let mut total_frames = 0u64;
        let mut total_bytes = 0u64;
        let mut saved_segment_count = 0usize;

        for seg in self
            .segments
            .iter()
            .filter(|seg| start_index.is_none_or(|start| seg.index >= start))
        {
            let seg_path = self.active_dir.join(&seg.file_name);
            let mut reader = File::open(&seg_path)
                .with_context(|| format!("Missing segment {}", seg_path.display()))?;
            let copied = std::io::copy(&mut reader, &mut out_writer)?;
            total_duration += seg.duration_seconds;
            total_frames += seg.frame_count;
            total_bytes += copied;
            saved_segment_count += 1;
        }
        out_writer.flush()?;
        drop(out_writer);

        // Replay audio is decoded to WAV; manual-session audio is already compact Opus.
        let (game_audio, discord_audio, mic_audio, has_game, has_discord, has_mic) =
            if let Some(paths) = session_audio {
                let game_audio = clip_dir.join("_game.opus");
                let discord_audio = clip_dir.join("_discord.opus");
                let mic_audio = clip_dir.join("_mic.opus");
                let copy_track =
                    |src: &Path, dst: &Path| -> bool { src.exists() && fs::copy(src, dst).is_ok() };
                (
                    game_audio.clone(),
                    discord_audio.clone(),
                    mic_audio.clone(),
                    copy_track(&paths.game, &game_audio),
                    copy_track(&paths.discord, &discord_audio),
                    copy_track(&paths.microphone, &mic_audio),
                )
            } else {
                let game_audio = clip_dir.join("_game.wav");
                let discord_audio = clip_dir.join("_discord.wav");
                let mic_audio = clip_dir.join("_mic.wav");
                let (has_game, has_discord, has_mic) = if let Some(a) = audio {
                    a.dump_tracks(&game_audio, &discord_audio, &mic_audio, total_duration)
                } else {
                    (false, false, false)
                };
                (
                    game_audio,
                    discord_audio,
                    mic_audio,
                    has_game,
                    has_discord,
                    has_mic,
                )
            };

        let mut tracks = Vec::new();
        // Zero-reencode video remux + AAC encode for independent audio tracks -> playable `.mp4`.
        let (video_file, raw_annex_b) = if let Some(ffmpeg) = find_ffmpeg() {
            let mp4_name = format!("{clip_id}.mp4");
            let mp4_path = clip_dir.join(&mp4_name);
            let mut cmd = Command::new(ffmpeg);
            cmd.creation_flags(CREATE_NO_WINDOW)
                .args(["-y", "-loglevel", "error", "-fflags", "+genpts", "-r"])
                .arg(self.fps.to_string())
                .args(["-i"])
                .arg(&raw_path);

            let mut next_input = 1usize;
            let game_idx = if has_game {
                cmd.arg("-i").arg(&game_audio);
                let i = next_input;
                next_input += 1;
                Some(i)
            } else {
                None
            };
            let discord_idx = if has_discord {
                cmd.arg("-i").arg(&discord_audio);
                let i = next_input;
                next_input += 1;
                Some(i)
            } else {
                None
            };
            let mic_idx = if has_mic {
                cmd.arg("-i").arg(&mic_audio);
                let i = next_input;
                Some(i)
            } else {
                None
            };

            cmd.args(["-map", "0:v:0"]);
            let mut audio_output_index = 0usize;
            if let Some(i) = game_idx {
                cmd.args(["-map", &format!("{i}:a:0")]);
                tracks.push(TrackMeta {
                    index: audio_output_index as u32,
                    label: "Game".to_string(),
                    source_process: Some("Windows application loopback".to_string()),
                });
                audio_output_index += 1;
            }
            if let Some(i) = discord_idx {
                cmd.args(["-map", &format!("{i}:a:0")]);
                tracks.push(TrackMeta {
                    index: audio_output_index as u32,
                    label: "Discord".to_string(),
                    source_process: Some("Discord.exe application loopback".to_string()),
                });
                audio_output_index += 1;
            }
            if let Some(i) = mic_idx {
                cmd.args(["-map", &format!("{i}:a:0")]);
                tracks.push(TrackMeta {
                    index: audio_output_index as u32,
                    label: "Microphone".to_string(),
                    source_process: None,
                });
            }

            cmd.args(["-c:v", "copy"]);
            if game_idx.is_some() || discord_idx.is_some() || mic_idx.is_some() {
                cmd.args([
                    "-c:a", "aac", "-b:a:0", "128k", "-b:a:1", "64k", "-b:a:2", "64k", "-t",
                ])
                .arg(format!("{total_duration:.3}"));
            }
            cmd.args(["-movflags", "+faststart"]).arg(&mp4_path);

            let status = cmd.status();
            let _ = fs::remove_file(&game_audio);
            let _ = fs::remove_file(&discord_audio);
            let _ = fs::remove_file(&mic_audio);

            if matches!(status, Ok(s) if s.success()) && mp4_path.exists() {
                total_bytes = fs::metadata(&mp4_path)
                    .map(|m| m.len())
                    .unwrap_or(total_bytes);
                let _ = fs::remove_file(&raw_path);
                (mp4_name, false)
            } else {
                warn!("FFmpeg remux failed; keeping raw Annex-B stream");
                tracks.clear();
                (raw_file, true)
            }
        } else {
            let _ = fs::remove_file(&game_audio);
            let _ = fs::remove_file(&discord_audio);
            let _ = fs::remove_file(&mic_audio);
            (raw_file, true)
        };

        let clip_start_s = (self.session_elapsed_s - total_duration).max(0.0);

        let bookmarks: Vec<ClipMarker> = self
            .pending_bookmarks
            .drain(..)
            .filter(|(t, _)| *t >= clip_start_s)
            .map(|(t, note)| ClipMarker {
                offset_seconds: ((t - clip_start_s) * 10.0).round() / 10.0,
                kind: "bookmark".to_string(),
                note,
            })
            .collect();

        let hardware_tags: Vec<ClipMarker> = self
            .pending_tags
            .drain(..)
            .filter(|(t, _, _)| *t >= clip_start_s)
            .map(|(t, kind, note)| ClipMarker {
                offset_seconds: ((t - clip_start_s) * 10.0).round() / 10.0,
                kind,
                note,
            })
            .collect();

        // Flush synchronized 1 Hz telemetry sidecar if samples exist.
        let mut telemetry_file = None;
        let samples: Vec<TelemetrySample> = self
            .telemetry_ring
            .iter()
            .filter(|(t, _)| *t >= clip_start_s)
            .map(|(t, s)| {
                let mut cloned = s.clone();
                cloned.offset_seconds = ((t - clip_start_s) * 10.0).round() / 10.0;
                cloned
            })
            .collect();
        if !samples.is_empty() {
            let t_name = format!("{clip_id}.telemetry.jsonl");
            let t_path = clip_dir.join(&t_name);
            let mut tw = BufWriter::new(File::create(&t_path)?);
            for s in &samples {
                if let Ok(line) = serde_json::to_string(s) {
                    let _ = writeln!(tw, "{line}");
                }
            }
            let _ = tw.flush();
            telemetry_file = Some(t_name);
        }

        let created_at = Utc::now();
        let game_label = game.clone().unwrap_or_else(|| "Unsorted".to_string());
        let meta = ClipMeta {
            id: clip_id.clone(),
            display_name: Some(format!(
                "{} · {}",
                game_label,
                created_at.format("%Y-%m-%d %H-%M-%S")
            )),
            folder: game_label.clone(),
            game,
            created_at,
            codec: self.codec,
            preset: self.preset,
            width: self.width,
            height: self.height,
            fps: self.fps,
            bitrate_kbps: self.bitrate_kbps,
            duration_seconds: total_duration,
            total_frames,
            total_bytes,
            segment_count: saved_segment_count,
            video_file: video_file.clone(),
            tracks,
            bookmarks,
            hardware_tags,
            raw_annex_b,
            published_url: None,
            telemetry_file,
            zero_copy_d3d11: true,
            lookahead_disabled: true,
            pvt_aq_disabled: true,
        };

        let meta_path = clip_dir.join(format!("{clip_id}.meta.json"));
        fs::write(&meta_path, serde_json::to_string_pretty(&meta)?)?;

        let final_path = clip_dir.join(video_file);
        info!(
            "Saved replay {} ({:.1}s, {} frames, {:.2} MB, {} segments, remuxed={}) -> {}",
            clip_id,
            total_duration,
            total_frames,
            total_bytes as f64 / (1024.0 * 1024.0),
            self.segments.len(),
            !raw_annex_b,
            final_path.display()
        );
        Ok(final_path)
    }

    pub fn recover_orphans(&mut self) -> Result<Option<PathBuf>> {
        let mut recovered = None;
        let Ok(batches) = fs::read_dir(&self.orphan_dir) else {
            return Ok(None);
        };
        for batch in batches.flatten() {
            if !batch.path().is_dir() {
                continue;
            }
            let mut segs: Vec<PathBuf> = fs::read_dir(batch.path())?
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.extension()
                        .and_then(|x| x.to_str())
                        .map(|x| x == "h264" || x == "hevc")
                        .unwrap_or(false)
                })
                .collect();
            segs.sort();
            if segs.is_empty() {
                let _ = fs::remove_dir_all(batch.path());
                continue;
            }
            let ext = segs[0]
                .extension()
                .and_then(|x| x.to_str())
                .unwrap_or("h264")
                .to_string();
            let clip_id = format!("recovered_{}", Utc::now().format("%Y%m%d_%H%M%S"));
            let clip_dir = self.clips_dir.join("Crash Recovery").join(&clip_id);
            fs::create_dir_all(&clip_dir)?;
            let raw_name = format!("{clip_id}.{ext}");
            let raw_path = clip_dir.join(&raw_name);
            let mut out = BufWriter::new(File::create(&raw_path)?);
            let mut total_bytes = 0u64;
            for seg in &segs {
                if let Ok(mut r) = File::open(seg) {
                    total_bytes += std::io::copy(&mut r, &mut out).unwrap_or(0);
                }
            }
            out.flush()?;
            let _ = fs::remove_dir_all(batch.path());

            let meta = ClipMeta {
                id: clip_id.clone(),
                display_name: Some(format!(
                    "Crash Recovery · {}",
                    Utc::now().format("%Y-%m-%d %H-%M-%S")
                )),
                folder: "Crash Recovery".to_string(),
                game: Some("Crash Recovery".to_string()),
                created_at: Utc::now(),
                codec: if ext == "hevc" {
                    Codec::Hevc
                } else {
                    Codec::H264
                },
                preset: self.preset,
                width: self.width,
                height: self.height,
                fps: self.fps,
                bitrate_kbps: self.bitrate_kbps,
                duration_seconds: (segs.len() * self.segment_seconds as usize) as f64,
                total_frames: 0,
                total_bytes,
                segment_count: segs.len(),
                video_file: raw_name,
                tracks: vec![],
                bookmarks: vec![],
                hardware_tags: vec![ClipMarker {
                    offset_seconds: 0.0,
                    kind: "crash_recovery".to_string(),
                    note: "Recovered from orphaned buffer segments after restart/crash".to_string(),
                }],
                raw_annex_b: true,
                published_url: None,
                telemetry_file: None,
                zero_copy_d3d11: true,
                lookahead_disabled: true,
                pvt_aq_disabled: true,
            };
            fs::write(
                clip_dir.join(format!("{clip_id}.meta.json")),
                serde_json::to_string_pretty(&meta)?,
            )?;
            recovered = Some(raw_path);
        }
        self.orphaned_count = count_orphaned_segments(&self.orphan_dir);
        Ok(recovered)
    }

    pub fn discard_orphans(&mut self) {
        let _ = fs::remove_dir_all(&self.orphan_dir);
        let _ = fs::create_dir_all(&self.orphan_dir);
        self.orphaned_count = 0;
    }

    pub fn active_segment_count(&self) -> usize {
        self.segments.len() + usize::from(self.current_writer.is_some())
    }

    pub fn buffer_seconds(&self) -> f64 {
        let completed: f64 = self.segments.iter().map(|s| s.duration_seconds).sum();
        completed + (self.current_frames as f64 / (self.fps.max(1) as f64))
    }

    pub fn cleanup_active(&mut self) {
        let _ = self.finalize_current_segment();
        while let Some(seg) = self.segments.pop_front() {
            let _ = fs::remove_file(self.active_dir.join(&seg.file_name));
        }
    }
}

fn count_orphaned_segments(orphan_dir: &Path) -> usize {
    let Ok(batches) = fs::read_dir(orphan_dir) else {
        return 0;
    };
    let mut count = 0usize;
    for batch in batches.flatten() {
        if batch.path().is_dir() {
            if let Ok(files) = fs::read_dir(batch.path()) {
                count += files
                    .flatten()
                    .filter(|f| is_valid_segment(&f.path()))
                    .count();
            }
        }
    }
    count
}

fn is_valid_segment(path: &Path) -> bool {
    let is_video = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext == "h264" || ext == "hevc");
    is_video
        && fs::metadata(path)
            .map(|metadata| metadata.len() > 0)
            .unwrap_or(false)
}
