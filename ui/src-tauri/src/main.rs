#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use chrono::Utc;
use serde::Serialize;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use synthclip_common::{
    default_config_path, find_ffmpeg, read_daemon_status, send_daemon_command, ClipMarker,
    ClipMeta, DaemonStatus, GameProfile, SynthClipConfig, TelemetrySample,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn daemon_status_is_live(status: &DaemonStatus) -> bool {
    if !status.running || status.pid == 0 {
        return false;
    }
    let Ok(updated_at) = chrono::DateTime::parse_from_rfc3339(&status.updated_at) else {
        return false;
    };
    let age = Utc::now().signed_duration_since(updated_at.with_timezone(&Utc));
    age >= chrono::Duration::seconds(-5) && age <= chrono::Duration::seconds(5)
}

fn is_nonempty_video_segment(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext == "h264" || ext == "hevc")
        && fs::metadata(path)
            .map(|metadata| metadata.len() > 0)
            .unwrap_or(false)
}

#[derive(Serialize)]
struct ClipEntry {
    dir: String,
    video_path: String,
    meta: ClipMeta,
    auto_tags: Vec<ClipMarker>,
    peak_vram_mb: f64,
    peak_gpu_temp_c: f32,
    peak_encode_latency_ms: f32,
}

#[derive(Serialize)]
struct AppOverview {
    status: DaemonStatus,
    config: SynthClipConfig,
    ffmpeg_available: bool,
    config_path: String,
}

fn find_daemon_exe() -> Option<PathBuf> {
    let current_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let mut candidates = vec![current_dir.join("synthclip-daemon.exe")];
    let mut ancestor = Some(current_dir.as_path());
    while let Some(dir) = ancestor {
        candidates.push(
            dir.join("target")
                .join("release")
                .join("synthclip-daemon.exe"),
        );
        candidates.push(dir.join("synthclip-daemon.exe"));
        ancestor = dir.parent();
    }
    candidates.into_iter().find(|path| path.is_file())
}

fn count_orphaned_segments(buffer_dir: &Path) -> usize {
    let orphan_dir = buffer_dir.join("orphaned");
    let Ok(batches) = fs::read_dir(&orphan_dir) else {
        return 0;
    };
    let mut count = 0usize;
    for batch in batches.flatten() {
        if batch.path().is_dir() {
            if let Ok(files) = fs::read_dir(batch.path()) {
                count += files
                    .flatten()
                    .filter(|file| is_nonempty_video_segment(&file.path()))
                    .count();
            }
        }
    }
    count
}

fn query_nvidia_smi() -> (f64, f64, f32, f32) {
    let output = Command::new("nvidia-smi")
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "--query-gpu=memory.used,memory.total,utilization.gpu,temperature.gpu",
            "--format=csv,noheader,nounits",
        ])
        .output();
    if let Ok(out) = output {
        let text = String::from_utf8_lossy(&out.stdout);
        if let Some(line) = text.lines().next() {
            let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
            if parts.len() >= 4 {
                let used = parts[0].parse::<f64>().unwrap_or(0.0);
                let total = parts[1].parse::<f64>().unwrap_or(10240.0);
                let util = parts[2].parse::<f32>().unwrap_or(0.0);
                let temp = parts[3].parse::<f32>().unwrap_or(0.0);
                return (used, total, util, temp);
            }
        }
    }
    (0.0, 10240.0, 0.0, 0.0)
}

fn analyze_telemetry(clip_dir: &Path, meta: &ClipMeta) -> (Vec<ClipMarker>, f64, f32, f32) {
    let mut tags = Vec::new();
    let mut peak_vram = 0.0f64;
    let mut peak_temp = 0.0f32;
    let mut peak_encode_latency = 0.0f32;
    let Some(ref tf) = meta.telemetry_file else {
        return (tags, peak_vram, peak_temp, peak_encode_latency);
    };
    let Ok(file) = File::open(clip_dir.join(tf)) else {
        return (tags, peak_vram, peak_temp, peak_encode_latency);
    };
    for line in BufReader::new(file).lines().map_while(|line| line.ok()) {
        if let Ok(s) = serde_json::from_str::<TelemetrySample>(&line) {
            peak_vram = peak_vram.max(s.vram_used_mb);
            peak_temp = peak_temp.max(s.gpu_temp_c);
            peak_encode_latency = peak_encode_latency.max(s.encode_latency_ms);
            if let Some(frame_time) = s.game_frame_time_ms.filter(|value| *value > 50.0) {
                tags.push(ClipMarker {
                    offset_seconds: s.offset_seconds,
                    kind: "frame_time_spike".to_string(),
                    note: format!("Game frame time exceeded 50 ms ({frame_time:.1} ms)"),
                });
            }
            if s.vram_used_mb >= 9500.0 && tags.len() < 12 {
                tags.push(ClipMarker {
                    offset_seconds: s.offset_seconds,
                    kind: "vram_high".to_string(),
                    note: format!("VRAM {:.1} GB (near 10 GB limit)", s.vram_used_mb / 1024.0),
                });
            }
        }
    }
    (tags, peak_vram, peak_temp, peak_encode_latency)
}

#[tauri::command]
fn get_overview() -> AppOverview {
    let cfg_path = default_config_path();
    let config = SynthClipConfig::load_or_default(Some(&cfg_path)).unwrap_or_default();
    let live_orphans = count_orphaned_segments(&config.buffer_dir);
    let mut status = read_daemon_status().unwrap_or_else(|| DaemonStatus {
        running: false,
        state: "stopped".to_string(),
        updated_at: Utc::now().to_rfc3339(),
        codec: config.codec.as_str().to_uppercase(),
        preset: config.preset.as_str().to_uppercase(),
        resolution: format!("{}x{}@{}", config.width, config.height, config.fps),
        ..Default::default()
    });
    if status.running && !daemon_status_is_live(&status) {
        status.running = false;
        status.state = "stopped".to_string();
        status.manual_recording = false;
        status.privacy_shield_active = false;
        status.last_error = Some(
            "Recorder heartbeat expired; the capture daemon stopped unexpectedly.".to_string(),
        );
    }
    // Always reflect real on-disk orphan count so Discard immediately clears the banner!
    status.orphaned_segments = live_orphans;
    // Always populate real GPU VRAM / Temp / Util even when recorder is stopped.
    if !status.running || status.vram_total_mb <= 0.0 {
        let (used, total, util, temp) = query_nvidia_smi();
        status.vram_used_mb = used;
        status.vram_total_mb = total;
        status.gpu_util_pct = util;
        status.gpu_temp_c = temp;
    }
    AppOverview {
        status,
        config,
        ffmpeg_available: find_ffmpeg().is_some(),
        config_path: cfg_path.to_string_lossy().to_string(),
    }
}

#[tauri::command]
fn save_config(config: SynthClipConfig) -> Result<String, String> {
    let path = default_config_path();
    let previous = SynthClipConfig::load_or_default(Some(&path)).unwrap_or_default();
    let restart_required = previous.codec != config.codec
        || previous.preset != config.preset
        || previous.width != config.width
        || previous.height != config.height
        || previous.fps != config.fps
        || previous.bitrate_kbps != config.bitrate_kbps
        || previous.monitor_index != config.monitor_index;
    config.save_to(&path)?;
    let _ = send_daemon_command("reload_config");
    Ok(if restart_required {
        "Saved. Restart the recorder to apply codec, preset, bitrate, resolution, FPS, or monitor changes.".to_string()
    } else {
        "Saved configuration".to_string()
    })
}

#[tauri::command]
fn start_daemon() -> Result<String, String> {
    if let Some(st) = read_daemon_status() {
        if daemon_status_is_live(&st) {
            return Ok("Daemon is already running".to_string());
        }
    }
    let exe = find_daemon_exe()
        .ok_or_else(|| "synthclip-daemon.exe not found (run cargo build --release)".to_string())?;
    Command::new(&exe)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Failed to start daemon: {e}"))?;
    Ok("SynthClip recorder started silently in the system tray".to_string())
}

#[tauri::command]
fn send_command(cmd: String) -> Result<String, String> {
    let config = SynthClipConfig::load_or_default(Some(&default_config_path())).unwrap_or_default();
    let daemon_running = read_daemon_status()
        .map(|status| daemon_status_is_live(&status))
        .unwrap_or(false);

    // Handle discard/recover directly on disk when daemon is stopped so buttons always work!
    if cmd == "discard_orphans" {
        let orphan_dir = config.buffer_dir.join("orphaned");
        let _ = fs::remove_dir_all(&orphan_dir);
        let _ = fs::create_dir_all(&orphan_dir);
        if daemon_running {
            let _ = send_daemon_command(&cmd);
        }
        return Ok("Orphaned chunks discarded".to_string());
    }
    if cmd == "recover_orphans" && !daemon_running {
        return recover_orphans_direct(&config);
    }

    send_daemon_command(&cmd)?;
    Ok(format!("Sent '{cmd}'"))
}

fn recover_orphans_direct(config: &SynthClipConfig) -> Result<String, String> {
    let orphan_dir = config.buffer_dir.join("orphaned");
    let Ok(batches) = fs::read_dir(&orphan_dir) else {
        return Ok("No orphaned chunks found".to_string());
    };
    let mut recovered_count = 0usize;
    for batch in batches.flatten() {
        if !batch.path().is_dir() {
            continue;
        }
        let mut segs: Vec<PathBuf> = fs::read_dir(batch.path())
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|path| is_nonempty_video_segment(path))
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
        let clip_dir = config.clips_dir.join("Crash Recovery").join(&clip_id);
        let _ = fs::create_dir_all(&clip_dir);
        let out_name = format!("{clip_id}.{ext}");
        let out_path = clip_dir.join(&out_name);
        if let Ok(mut out) = File::create(&out_path) {
            let mut total = 0u64;
            for seg in &segs {
                if let Ok(mut r) = File::open(seg) {
                    total += std::io::copy(&mut r, &mut out).unwrap_or(0);
                }
            }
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
                    synthclip_common::Codec::Hevc
                } else {
                    synthclip_common::Codec::H264
                },
                preset: config.preset,
                width: config.width,
                height: config.height,
                fps: config.fps,
                bitrate_kbps: config.bitrate_kbps,
                duration_seconds: (segs.len() as u32 * config.segment_seconds) as f64,
                total_frames: 0,
                total_bytes: total,
                segment_count: segs.len(),
                video_file: out_name,
                tracks: vec![],
                bookmarks: vec![],
                hardware_tags: vec![],
                raw_annex_b: true,
                published_url: None,
                telemetry_file: None,
                zero_copy_d3d11: true,
                lookahead_disabled: true,
                pvt_aq_disabled: true,
            };
            if let Ok(json) = serde_json::to_string_pretty(&meta) {
                let _ = fs::write(clip_dir.join(format!("{clip_id}.meta.json")), json);
            }
            recovered_count += 1;
        }
        let _ = fs::remove_dir_all(batch.path());
    }
    Ok(format!("Recovered {recovered_count} clip(s)"))
}

#[tauri::command]
fn list_clips() -> Vec<ClipEntry> {
    let config = SynthClipConfig::load_or_default(Some(&default_config_path())).unwrap_or_default();
    let mut entries = Vec::new();
    let mut clip_dirs = Vec::new();
    collect_clip_dirs(&config.clips_dir, 0, &mut clip_dirs);
    for dir in clip_dirs {
        let Ok(files) = fs::read_dir(&dir) else {
            continue;
        };
        for f in files.flatten() {
            let p = f.path();
            if p.file_name()
                .and_then(|x| x.to_str())
                .map(|x| x.ends_with(".meta.json"))
                .unwrap_or(false)
            {
                if let Ok(text) = fs::read_to_string(&p) {
                    if let Ok(mut meta) = serde_json::from_str::<ClipMeta>(&text) {
                        // Backfill the user-facing library identity for clips created before
                        // rename/folder metadata existed. This keeps the library consistent
                        // without rewriting files during a read-only refresh.
                        let game_label =
                            meta.game.clone().unwrap_or_else(|| "Unsorted".to_string());
                        if meta.display_name.is_none() {
                            meta.display_name = Some(format!(
                                "{} · {}",
                                game_label,
                                meta.created_at.format("%Y-%m-%d %H-%M-%S")
                            ));
                        }
                        if meta.folder.trim().is_empty() {
                            meta.folder = game_label;
                        }
                        let (auto_tags, peak_vram_mb, peak_gpu_temp_c, peak_encode_latency_ms) =
                            analyze_telemetry(&dir, &meta);
                        let video_path = dir.join(&meta.video_file).to_string_lossy().to_string();
                        entries.push(ClipEntry {
                            dir: dir.to_string_lossy().to_string(),
                            video_path,
                            meta,
                            auto_tags,
                            peak_vram_mb,
                            peak_gpu_temp_c,
                            peak_encode_latency_ms,
                        });
                    }
                }
            }
        }
    }
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.meta.created_at));
    entries
}

fn collect_clip_dirs(root: &Path, depth: u32, output: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let has_meta = fs::read_dir(&path)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|file| {
                file.path()
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.ends_with(".meta.json"))
                    .unwrap_or(false)
            });
        if has_meta {
            output.push(path);
        } else if depth < 2 {
            collect_clip_dirs(&path, depth + 1, output);
        }
    }
}

fn normalize_library_folder(raw: &str, fallback: &str) -> String {
    let cleaned = raw
        .replace('\\', "/")
        .split('/')
        .map(str::trim)
        .filter(|part| !part.is_empty() && *part != "." && *part != "..")
        .collect::<Vec<_>>()
        .join("/");
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned
    }
}

#[tauri::command]
fn update_clip_metadata(
    clip_dir: String,
    display_name: String,
    folder: String,
) -> Result<String, String> {
    let dir = validate_clip_directory(&clip_dir)?;
    let meta_path = fs::read_dir(&dir)
        .map_err(|e| format!("Failed to read clip folder: {e}"))?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.ends_with(".meta.json"))
                .unwrap_or(false)
        })
        .ok_or_else(|| "Clip metadata file not found".to_string())?;
    let text =
        fs::read_to_string(&meta_path).map_err(|e| format!("Failed to read metadata: {e}"))?;
    let mut meta: ClipMeta =
        serde_json::from_str(&text).map_err(|e| format!("Invalid clip metadata: {e}"))?;
    let fallback = meta.game.clone().unwrap_or_else(|| "Unsorted".to_string());
    let name = display_name.trim();
    if name.is_empty() {
        return Err("A clip name is required".to_string());
    }
    meta.display_name = Some(name.to_string());
    meta.folder = normalize_library_folder(&folder, &fallback);
    fs::write(
        &meta_path,
        serde_json::to_string_pretty(&meta)
            .map_err(|e| format!("Failed to serialize metadata: {e}"))?,
    )
    .map_err(|e| format!("Failed to save clip metadata: {e}"))?;
    Ok(meta.display_name.unwrap_or_default())
}

#[tauri::command]
fn get_clip_telemetry(clip_dir: String, telemetry_file: String) -> Vec<TelemetrySample> {
    let Ok(directory) = validate_clip_directory(&clip_dir) else {
        return Vec::new();
    };
    let Ok(path) = validate_clip_file(&directory, &telemetry_file) else {
        return Vec::new();
    };
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    BufReader::new(file)
        .lines()
        .map_while(|line| line.ok())
        .filter_map(|line| serde_json::from_str::<TelemetrySample>(&line).ok())
        .collect()
}

#[tauri::command]
fn open_folder(path: String) -> Result<(), String> {
    let _ = fs::create_dir_all(&path);
    Command::new("explorer.exe")
        .arg(&path)
        .spawn()
        .map_err(|e| format!("Failed to open folder: {e}"))?;
    Ok(())
}

#[tauri::command]
fn open_game_clips(game: String) -> Result<(), String> {
    let config = SynthClipConfig::load_or_default(Some(&default_config_path())).unwrap_or_default();
    let folder = game
        .trim()
        .replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "_");
    let path = config.clips_dir.join(if folder.is_empty() {
        "Other Recordings"
    } else {
        folder.as_str()
    });
    open_folder(path.to_string_lossy().to_string())
}

#[tauri::command]
fn open_clip_file(path: String) -> Result<(), String> {
    let config = SynthClipConfig::load_or_default(Some(&default_config_path())).unwrap_or_default();
    let root = fs::canonicalize(&config.clips_dir)
        .map_err(|e| format!("Could not resolve clips directory: {e}"))?;
    let clip = fs::canonicalize(path).map_err(|e| format!("Could not resolve clip file: {e}"))?;
    if !clip.starts_with(&root) || !clip.is_file() {
        return Err("Clip file must be inside the configured clips directory".to_string());
    }
    Command::new("explorer.exe")
        .arg(clip)
        .spawn()
        .map_err(|e| format!("Failed to open clip: {e}"))?;
    Ok(())
}

#[tauri::command]
fn delete_clip(clip_dir: String) -> Result<(), String> {
    let p = PathBuf::from(&clip_dir);
    if !p.exists() {
        return Ok(());
    }
    let p = validate_clip_directory(&clip_dir)?;
    fs::remove_dir_all(&p).map_err(|e| format!("Failed to delete clip: {e}"))?;
    Ok(())
}

fn validate_clip_directory(clip_dir: &str) -> Result<PathBuf, String> {
    let config = SynthClipConfig::load_or_default(Some(&default_config_path())).unwrap_or_default();
    validate_clip_directory_under(&config.clips_dir, Path::new(clip_dir))
}

fn validate_clip_directory_under(root: &Path, candidate: &Path) -> Result<PathBuf, String> {
    let root =
        fs::canonicalize(root).map_err(|e| format!("Could not resolve clips directory: {e}"))?;
    let directory = fs::canonicalize(candidate)
        .map_err(|e| format!("Could not resolve clip directory: {e}"))?;
    if directory == root || !directory.starts_with(&root) || !directory.is_dir() {
        return Err("Clip directory must be a child of the configured clips directory".to_string());
    }
    let has_metadata = fs::read_dir(&directory)
        .map_err(|e| format!("Could not inspect clip directory: {e}"))?
        .flatten()
        .any(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.ends_with(".meta.json"))
        });
    if !has_metadata {
        return Err("Directory does not contain SynthClip clip metadata".to_string());
    }
    Ok(directory)
}

fn validate_clip_file(clip_dir: &Path, file_name: &str) -> Result<PathBuf, String> {
    let name = Path::new(file_name);
    if name.file_name().and_then(|value| value.to_str()) != Some(file_name) {
        return Err("Clip file name must not contain a path".to_string());
    }
    let path = fs::canonicalize(clip_dir.join(name))
        .map_err(|e| format!("Could not resolve clip file: {e}"))?;
    if !path.starts_with(clip_dir) || !path.is_file() {
        return Err("Clip file must be inside its clip directory".to_string());
    }
    Ok(path)
}

#[derive(serde::Deserialize)]
struct TrackMuteRange {
    start: f64,
    end: f64,
    #[serde(default)]
    replacement: Option<String>,
}

#[derive(serde::Deserialize)]
struct TrackSetting {
    index: usize,
    volume: f64,
    muted: bool,
    mute_ranges: Vec<TrackMuteRange>,
}

type AudioMuteRange = (f64, f64, Option<String>);
type ActiveAudioTrack = (usize, f64, Vec<AudioMuteRange>);

#[derive(serde::Deserialize)]
struct EditClipOptions {
    clip_dir: String,
    video_file: String,
    trim_start: f64,
    trim_end: f64,
    speed: f64,
    fade_in: f64,
    fade_out: f64,
    color_preset: String,
    gamma: f64,
    brightness: f64,
    contrast: f64,
    saturation: f64,
    motion_effect: String,
    aspect_ratio: String,
    text_overlay: String,
    text_position: String,
    text_color: String,
    text_size: u32,
    text_animation: String,
    text_start: f64,
    text_end: f64,
    original_volume: f64,
    mute_original: bool,
    track_settings: Option<Vec<TrackSetting>>,
    music_path: Option<String>,
    music_volume: f64,
    burn_telemetry: bool,
}

#[derive(Serialize)]
struct LowLightAnalysis {
    avg_luma: f64,
    is_dark: bool,
    label: String,
    recommended_gamma: f64,
    recommended_brightness: f64,
    recommended_contrast: f64,
    recommended_saturation: f64,
}

fn count_audio_streams(video_path: &Path) -> usize {
    let Some(ffprobe) = synthclip_common::find_ffprobe() else {
        return 1;
    };
    let out = Command::new(ffprobe)
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "-v",
            "error",
            "-select_streams",
            "a",
            "-show_entries",
            "stream=index",
            "-of",
            "csv=p=0",
        ])
        .arg(video_path)
        .output();
    if let Ok(o) = out {
        let s = String::from_utf8_lossy(&o.stdout);
        return s.lines().filter(|l| !l.trim().is_empty()).count();
    }
    1
}

#[tauri::command]
fn analyze_clip_brightness(
    clip_dir: String,
    video_file: String,
) -> Result<LowLightAnalysis, String> {
    let ffmpeg = find_ffmpeg().ok_or_else(|| "ffmpeg.exe not found".to_string())?;
    let directory = validate_clip_directory(&clip_dir)?;
    let src = validate_clip_file(&directory, &video_file)?;
    // Sample up to 24 evenly spaced frames across the clip using signalstats YAVG.
    let output = Command::new(ffmpeg)
        .creation_flags(CREATE_NO_WINDOW)
        .args(["-loglevel", "info", "-t", "20", "-i"])
        .arg(&src)
        .args([
            "-vf",
            "fps=0.5,signalstats,metadata=print:key=lavfi.signalstats.YAVG",
            "-f",
            "null",
            "-",
        ])
        .output()
        .map_err(|e| format!("Failed to analyze clip brightness: {e}"))?;

    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut vals: Vec<f64> = Vec::new();
    for line in stderr.lines() {
        if let Some(pos) = line.find("YAVG=") {
            let num_str = line[pos + 5..].trim();
            if let Ok(v) = num_str.parse::<f64>() {
                vals.push(v);
            }
        }
    }
    let avg_luma = if vals.is_empty() {
        110.0
    } else {
        vals.iter().sum::<f64>() / vals.len() as f64
    };

    let (is_dark, label, gamma, brightness, contrast, saturation) = if avg_luma < 45.0 {
        (
            true,
            format!(
                "Very dark scene detected (avg brightness {:.0}/255) — Ultra Dark Rescue applied",
                avg_luma
            ),
            1.28,
            0.04,
            1.05,
            1.0,
        )
    } else if avg_luma < 85.0 {
        (
            true,
            format!(
                "Low-light scene detected (avg brightness {:.0}/255) — Night Boost applied",
                avg_luma
            ),
            1.15,
            0.025,
            1.04,
            1.02,
        )
    } else if avg_luma < 118.0 {
        (
            false,
            format!(
                "Slightly dim scene (avg brightness {:.0}/255) — gentle lift applied",
                avg_luma
            ),
            1.08,
            0.01,
            1.02,
            1.02,
        )
    } else {
        (
            false,
            format!(
                "Scene is well-lit (avg brightness {:.0}/255) — no heavy boost needed",
                avg_luma
            ),
            1.0,
            0.0,
            1.0,
            1.0,
        )
    };

    Ok(LowLightAnalysis {
        avg_luma,
        is_dark,
        label,
        recommended_gamma: gamma,
        recommended_brightness: brightness,
        recommended_contrast: contrast,
        recommended_saturation: saturation,
    })
}

fn build_atempo_chain(speed: f64) -> String {
    let mut s = speed.clamp(0.25, 4.0);
    let mut filters = Vec::new();
    while s < 0.5 {
        filters.push("atempo=0.5".to_string());
        s /= 0.5;
    }
    while s > 2.0 {
        filters.push("atempo=2.0".to_string());
        s /= 2.0;
    }
    filters.push(format!("atempo={s:.3}"));
    filters.join(",")
}

fn srt_timestamp(seconds: f64) -> String {
    let millis = (seconds.max(0.0) * 1000.0).round() as u64;
    let hours = millis / 3_600_000;
    let minutes = (millis / 60_000) % 60;
    let seconds = (millis / 1000) % 60;
    let fraction = millis % 1000;
    format!("{hours:02}:{minutes:02}:{seconds:02},{fraction:03}")
}

fn telemetry_subtitle_text(clip_dir: &Path, opts: &EditClipOptions, speed: f64) -> Option<PathBuf> {
    let video_stem = Path::new(&opts.video_file)
        .file_stem()
        .and_then(|stem| stem.to_str())?;
    let metadata_path = clip_dir.join(format!("{video_stem}.meta.json"));
    let metadata: ClipMeta = serde_json::from_slice(&fs::read(metadata_path).ok()?).ok()?;
    let telemetry_name = metadata.telemetry_file?;
    let telemetry_path = validate_clip_file(clip_dir, &telemetry_name).ok()?;
    let text = fs::read_to_string(telemetry_path).ok()?;
    let samples: Vec<TelemetrySample> = text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    if samples.is_empty() {
        return None;
    }

    let out_path = clip_dir.join(format!(".synthclip_telemetry_{}.srt", std::process::id()));
    let mut subtitles = String::new();
    let mut cue = 1;
    for (index, sample) in samples.iter().enumerate() {
        let sample_start = sample.offset_seconds;
        let sample_end = samples
            .get(index + 1)
            .map(|next| next.offset_seconds)
            .unwrap_or(sample_start + 1.0);
        let start = sample_start.max(opts.trim_start);
        let end = sample_end.min(opts.trim_end);
        if end <= start {
            continue;
        }
        let displayed_start = (start - opts.trim_start) / speed;
        let displayed_end = (end - opts.trim_start) / speed;
        subtitles.push_str(&format!(
            "{cue}\n{} --> {}\nVRAM {:.1}/{:.1} GB  |  GPU {:.0}%  |  {:.0} C  |  CPU {:.0}%\n\n",
            srt_timestamp(displayed_start),
            srt_timestamp(displayed_end),
            sample.vram_used_mb / 1024.0,
            sample.vram_total_mb / 1024.0,
            sample.gpu_util_pct,
            sample.gpu_temp_c,
            sample.cpu_pct
        ));
        cue += 1;
    }
    if cue == 1 || fs::write(&out_path, subtitles).is_err() {
        return None;
    }
    Some(out_path)
}

fn escape_drawtext(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(':', "\\:")
        .replace('\'', "\\'")
        .replace('%', "\\%")
}

#[tauri::command]
fn pick_audio_file() -> Option<String> {
    let script = "Add-Type -AssemblyName System.Windows.Forms; $f = New-Object System.Windows.Forms.OpenFileDialog; $f.Filter = 'Audio Files|*.mp3;*.wav;*.m4a;*.ogg;*.flac|All Files|*.*'; $f.Title = 'Select Background Music'; if ($f.ShowDialog() -eq 'OK') { Write-Output $f.FileName }";
    let out = Command::new("powershell.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .args(["-NoProfile", "-STA", "-Command", script])
        .output()
        .ok()?;
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if path.is_empty() {
        None
    } else {
        Some(path)
    }
}

#[tauri::command]
fn edit_clip_advanced(opts: EditClipOptions) -> Result<String, String> {
    let ffmpeg = find_ffmpeg().ok_or_else(|| "ffmpeg.exe not found".to_string())?;
    let clip_dir = validate_clip_directory(&opts.clip_dir)?;
    let src = validate_clip_file(&clip_dir, &opts.video_file)?;
    let stem = Path::new(&opts.video_file)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    let stamp = Utc::now().format("%H%M%S");
    let out = clip_dir.join(format!("{stem}_edit_{stamp}.mp4"));

    let raw_dur = if opts.trim_end > opts.trim_start {
        opts.trim_end - opts.trim_start
    } else {
        1.0
    };
    let speed = opts.speed.clamp(0.25, 4.0);
    let final_dur = (raw_dur / speed).max(0.2);

    let has_text = !opts.text_overlay.trim().is_empty();
    let has_music = opts
        .music_path
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    let gamma_val = opts.gamma.clamp(0.4, 3.0);
    let needs_video_reencode = (speed - 1.0).abs() > 0.01
        || opts.fade_in > 0.01
        || opts.fade_out > 0.01
        || opts.color_preset != "original"
        || (gamma_val - 1.0).abs() > 0.01
        || opts.brightness.abs() > 0.01
        || (opts.contrast - 1.0).abs() > 0.01
        || (opts.saturation - 1.0).abs() > 0.01
        || opts.motion_effect != "none"
        || opts.aspect_ratio != "original"
        || has_text
        || opts.burn_telemetry;
    let telemetry_subtitle = if opts.burn_telemetry {
        telemetry_subtitle_text(&clip_dir, &opts, speed)
    } else {
        None
    };

    let mut cmd = Command::new(ffmpeg);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.args(["-y", "-loglevel", "error"]);
    if opts.trim_start > 0.0 {
        cmd.args(["-ss", &format!("{:.2}", opts.trim_start)]);
    }
    if opts.trim_end > opts.trim_start {
        cmd.args(["-to", &format!("{:.2}", opts.trim_end)]);
    }
    cmd.arg("-i").arg(&src);

    if let Some(ref m) = opts.music_path {
        if !m.trim().is_empty() {
            cmd.args(["-stream_loop", "-1", "-i", m.trim()]);
        }
    }

    if needs_video_reencode {
        let mut vf: Vec<String> = Vec::new();

        // Speed
        if (speed - 1.0).abs() > 0.01 {
            vf.push(format!("setpts={:.4}*PTS", 1.0 / speed));
        }

        // Aspect ratio crop
        match opts.aspect_ratio.as_str() {
            "9:16" => {
                vf.push("crop=min(iw\\,ih*9/16):ih:(iw-ow)/2:0,scale=720:1280".to_string());
            }
            "1:1" => {
                vf.push(
                    "crop=min(iw\\,ih):min(iw\\,ih):(iw-ow)/2:(ih-oh)/2,scale=720:720".to_string(),
                );
            }
            _ => {}
        }

        // Resolve constant target dimensions so FFmpeg never hits mid-stream size changes.
        let (base_w, base_h) = match opts.aspect_ratio.as_str() {
            "9:16" => (720u32, 1280u32),
            "1:1" => (720u32, 720u32),
            _ => {
                let meta_path = Path::new(&opts.clip_dir).join(format!(
                    "{}.meta.json",
                    Path::new(&opts.video_file)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("clip")
                ));
                fs::read_to_string(&meta_path)
                    .ok()
                    .and_then(|t| serde_json::from_str::<ClipMeta>(&t).ok())
                    .map(|m| ((m.width & !1).max(320), (m.height & !1).max(240)))
                    .unwrap_or((1280, 720))
            }
        };

        // Motion animation effects (constant output dimensions via zoompan)
        let total_frames = (final_dur * 30.0).max(1.0);
        match opts.motion_effect.as_str() {
            "zoom_in" => {
                vf.push(format!(
                    "zoompan=z='min(1+0.14*on/{total_frames:.1}\\,1.14)':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d=1:s={base_w}x{base_h}:fps=30"
                ));
            }
            "zoom_out" => {
                vf.push(format!(
                    "zoompan=z='max(1.14-0.14*on/{total_frames:.1}\\,1.0)':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d=1:s={base_w}x{base_h}:fps=30"
                ));
            }
            "pulse" => {
                vf.push(format!(
                    "zoompan=z='1+0.045*abs(sin(on/14.0))':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d=1:s={base_w}x{base_h}:fps=30"
                ));
            }
            _ => {}
        }

        // Color preset + fine adjustments (including true gamma for low-light rescue)
        let (mut gm, mut br, mut ct, mut sat) =
            (gamma_val, opts.brightness, opts.contrast, opts.saturation);
        match opts.color_preset.as_str() {
            "night_boost" => {
                gm *= 1.18;
                br += 0.02;
                ct *= 1.06;
                sat *= 1.04;
            }
            "ultra_dark" => {
                gm *= 1.35;
                br += 0.03;
                ct *= 1.08;
                sat *= 1.02;
            }
            "hdr_punch" => {
                gm *= 1.06;
                ct *= 1.10;
                sat *= 1.12;
            }
            "vibrant" => {
                ct *= 1.05;
                sat *= 1.15;
            }
            "cinematic" => {
                br -= 0.015;
                ct *= 1.08;
                sat *= 0.92;
            }
            "contrast" => {
                ct *= 1.12;
            }
            "noir" => {
                sat = 0.0;
                ct *= 1.10;
            }
            "cool" => {
                sat *= 1.08;
                vf.push("colorbalance=bs=0.05:bm=0.03:gs=0.02".to_string());
            }
            _ => {}
        }
        let gm = gm.clamp(0.4, 3.0);
        if (gm - 1.0).abs() > 0.01
            || br.abs() > 0.01
            || (ct - 1.0).abs() > 0.01
            || (sat - 1.0).abs() > 0.01
        {
            vf.push(format!(
                "eq=gamma={gm:.2}:brightness={br:.2}:contrast={ct:.2}:saturation={sat:.2}"
            ));
        }

        // Text / title overlay with animation
        if has_text {
            let escaped = escape_drawtext(opts.text_overlay.trim());
            let font_path = if Path::new(r"C:\Windows\Fonts\segoeuib.ttf").exists() {
                "C\\:/Windows/Fonts/segoeuib.ttf"
            } else {
                "C\\:/Windows/Fonts/arial.ttf"
            };
            let t0 = opts.text_start.max(0.0);
            let t1 = if opts.text_end > t0 {
                opts.text_end.min(final_dur)
            } else {
                final_dur
            };
            let y_base = match opts.text_position.as_str() {
                "top" => "h*0.10",
                "center" => "(h-text_h)/2",
                _ => "h*0.80",
            };
            let y_expr = match opts.text_animation.as_str() {
                "slide_up" => format!("{y_base}+40*max(0\\,1-(t-{t0:.2})/0.45)"),
                _ => y_base.to_string(),
            };
            let alpha_expr = match opts.text_animation.as_str() {
                "fade" => format!(
                    "if(lt(t\\,{t0:.2})\\,0\\,if(lt(t\\,{:.2})\\,(t-{t0:.2})/0.4\\,if(lt(t\\,{:.2})\\,1\\,max(0\\,({t1:.2}-t)/0.4))))",
                    t0 + 0.4,
                    (t1 - 0.4).max(t0 + 0.4)
                ),
                "pop" => format!("if(between(t\\,{t0:.2}\\,{t1:.2})\\,1\\,0)"),
                _ => "1".to_string(),
            };
            let color = if opts.text_color.starts_with('#') {
                opts.text_color.replace('#', "0x")
            } else {
                opts.text_color.clone()
            };
            let size = opts.text_size.clamp(16, 120);
            vf.push(format!(
                "drawtext=fontfile='{font_path}':text='{escaped}':fontsize={size}:fontcolor={color}:shadowcolor=black@0.75:shadowx=2:shadowy=2:x=(w-text_w)/2:y='{y_expr}':alpha='{alpha_expr}':enable='between(t\\,{t0:.2}\\,{t1:.2})'"
            ));
        }

        if let Some(path) = &telemetry_subtitle {
            let escaped = path
                .to_string_lossy()
                .replace('\\', "/")
                .replace(':', "\\:")
                .replace('\'', "\\'")
                .replace(',', "\\,");
            vf.push(format!(
                "subtitles=filename='{escaped}':force_style='FontName=Arial,FontSize=16,PrimaryColour=&H00D6E62E,BackColour=&H99000000,BorderStyle=3,Outline=1,Shadow=0,Alignment=2,MarginV=24'"
            ));
        } else if opts.burn_telemetry {
            return Err("This clip has no readable telemetry sidecar to burn in".to_string());
        }

        // Ensure even dimensions for H.264 yuv420p
        vf.push("scale=trunc(iw/2)*2:trunc(ih/2)*2".to_string());

        // Fade In / Fade Out
        if opts.fade_in > 0.01 {
            vf.push(format!("fade=t=in:st=0:d={:.2}", opts.fade_in));
        }
        if opts.fade_out > 0.01 && final_dur > opts.fade_out {
            vf.push(format!(
                "fade=t=out:st={:.2}:d={:.2}",
                (final_dur - opts.fade_out).max(0.0),
                opts.fade_out
            ));
        }

        cmd.args(["-vf", &vf.join(",")]);
        cmd.args([
            "-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p",
        ]);
    } else {
        cmd.args(["-c:v", "copy"]);
    }

    // Audio pipeline (supports per-track volume, mute, mute time ranges & background music)
    let stream_count = count_audio_streams(&src);
    let active_tracks: Vec<ActiveAudioTrack> = if opts.mute_original || stream_count == 0 {
        Vec::new()
    } else if let Some(ref ts) = opts.track_settings {
        ts.iter()
            .filter(|t| t.index < stream_count && !t.muted)
            .map(|t| {
                let vol = (t.volume * opts.original_volume).clamp(0.0, 2.5);
                let ranges = t
                    .mute_ranges
                    .iter()
                    .filter(|r| r.end > r.start)
                    .map(|r| {
                        let rs = (r.start - opts.trim_start).max(0.0) / speed;
                        let re = (r.end - opts.trim_start).max(0.0) / speed;
                        (rs, re, r.replacement.clone())
                    })
                    .filter(|(s, e, _)| *e > *s)
                    .collect();
                (t.index, vol, ranges)
            })
            .collect()
    } else {
        (0..stream_count)
            .map(|idx| (idx, opts.original_volume.clamp(0.0, 2.0), Vec::new()))
            .collect()
    };

    if active_tracks.is_empty() && !has_music {
        cmd.arg("-an");
    } else {
        let mut fc_parts: Vec<String> = Vec::new();
        let mut mix_labels: Vec<String> = Vec::new();

        for (i, (stream_idx, vol, ranges)) in active_tracks.iter().enumerate() {
            let label = format!("atrk{i}");
            let mut chain: Vec<String> = Vec::new();
            if (speed - 1.0).abs() > 0.01 {
                chain.push(build_atempo_chain(speed));
            }
            chain.push(format!("volume={vol:.2}"));
            for (range_idx, (rs, re, replacement)) in ranges.iter().enumerate() {
                chain.push(format!("volume=0:enable='between(t\\,{rs:.2}\\,{re:.2})'"));
                if let Some(kind) = replacement
                    .as_deref()
                    .filter(|kind| *kind == "beep" || *kind == "quack")
                {
                    let rep_label = format!("rep{i}_{range_idx}");
                    let delay_ms = (rs.max(0.0) * 1000.0).round() as u64;
                    if kind == "beep" {
                        let rep_duration = (re - rs).max(0.1);
                        fc_parts.push(format!(
                            "sine=frequency=880:sample_rate=48000:duration={rep_duration:.2},volume=0.26,adelay={delay_ms}|{delay_ms}[{rep_label}]"
                        ));
                    } else {
                        // A short, descending harmonic honk reads as a duck quack rather
                        // than the continuous low tone that used to be called a quack.
                        let rep_duration = (re - rs).clamp(0.08, 0.32);
                        let fade_out = (rep_duration * 0.25).max(0.02);
                        let fade_start = (rep_duration - fade_out).max(0.0);
                        fc_parts.push(format!(
                            "aevalsrc=0.18*(sin(2*PI*(520*t-460*t*t))+0.48*sin(2*PI*(1040*t-920*t*t))+0.2*sin(2*PI*(1560*t-1380*t*t))):s=48000:d={rep_duration:.2},afade=t=in:st=0:d=0.01,afade=t=out:st={fade_start:.2}:d={fade_out:.2},adelay={delay_ms}|{delay_ms}[{rep_label}]"
                        ));
                    }
                    mix_labels.push(format!("[{rep_label}]"));
                }
            }
            fc_parts.push(format!("[0:a:{stream_idx}]{}[{label}]", chain.join(",")));
            mix_labels.push(format!("[{label}]"));
        }

        if has_music {
            let m_vol = opts.music_volume.clamp(0.0, 2.0);
            fc_parts.push(format!("[1:a]volume={m_vol:.2}[amusic]"));
            mix_labels.push("[amusic]".to_string());
        }

        let mut post_af: Vec<String> = Vec::new();
        if opts.fade_in > 0.01 {
            post_af.push(format!("afade=t=in:st=0:d={:.2}", opts.fade_in));
        }
        if opts.fade_out > 0.01 && final_dur > opts.fade_out {
            post_af.push(format!(
                "afade=t=out:st={:.2}:d={:.2}",
                (final_dur - opts.fade_out).max(0.0),
                opts.fade_out
            ));
        }

        if mix_labels.len() == 1 {
            if !post_af.is_empty() {
                fc_parts.push(format!(
                    "{}[aout_pre];[aout_pre]{}[aout]",
                    mix_labels[0],
                    post_af.join(",")
                ));
            } else {
                fc_parts.push(format!("{}anull[aout]", mix_labels[0]));
            }
        } else {
            let mut amix = format!(
                "{}amix=inputs={}:duration=first:dropout_transition=2",
                mix_labels.join(""),
                mix_labels.len()
            );
            if !post_af.is_empty() {
                amix.push(',');
                amix.push_str(&post_af.join(","));
            }
            amix.push_str("[aout]");
            fc_parts.push(amix);
        }

        let fc = fc_parts.join(";");
        cmd.args(["-filter_complex", &fc, "-map", "0:v:0", "-map", "[aout]"]);
        cmd.args(["-c:a", "aac", "-b:a", "192k", "-shortest"]);
    }

    cmd.args(["-t", &format!("{final_dur:.2}"), "-movflags", "+faststart"])
        .arg(&out);

    let output = cmd
        .output()
        .map_err(|e| format!("FFmpeg failed to run: {e}"))?;
    if let Some(path) = &telemetry_subtitle {
        let _ = fs::remove_file(path);
    }
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "Export failed: {}",
            err.lines().last().unwrap_or("unknown FFmpeg error")
        ));
    }
    Ok(out.to_string_lossy().to_string())
}

#[tauri::command]
fn edit_clip(
    clip_dir: String,
    video_file: String,
    trim_start: f64,
    trim_end: f64,
    music_path: Option<String>,
) -> Result<String, String> {
    let ffmpeg = find_ffmpeg().ok_or_else(|| "ffmpeg.exe not found".to_string())?;
    let clip_dir = validate_clip_directory(&clip_dir)?;
    let src = validate_clip_file(&clip_dir, &video_file)?;
    let stem = Path::new(&video_file)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    let stamp = Utc::now().format("%H%M%S");
    let out = clip_dir.join(format!("{stem}_edit_{stamp}.mp4"));

    let mut cmd = Command::new(ffmpeg);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.args(["-y", "-loglevel", "error"]);
    if trim_start > 0.0 {
        cmd.args(["-ss", &format!("{trim_start:.2}")]);
    }
    if trim_end > trim_start {
        cmd.args(["-to", &format!("{trim_end:.2}")]);
    }
    cmd.arg("-i").arg(&src);

    if let Some(m) = music_path.filter(|s| !s.trim().is_empty()) {
        cmd.arg("-i").arg(m.trim());
        cmd.args(["-c:v", "copy", "-c:a", "aac", "-shortest"]);
    } else {
        cmd.args(["-c", "copy"]);
    }
    cmd.args(["-movflags", "+faststart"]).arg(&out);

    let status = cmd.status().map_err(|e| format!("FFmpeg failed: {e}"))?;
    if !status.success() {
        return Err("Clip edit failed (check trim times or music path)".to_string());
    }
    Ok(out.to_string_lossy().to_string())
}

#[tauri::command]
fn generate_contact_sheet(
    clip_dir: String,
    video_file: String,
    interval: u32,
) -> Result<String, String> {
    let ffmpeg = find_ffmpeg().ok_or_else(|| "ffmpeg.exe not found".to_string())?;
    let clip_dir = validate_clip_directory(&clip_dir)?;
    let src = validate_clip_file(&clip_dir, &video_file)?;
    let stem = Path::new(&video_file)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    let out = clip_dir.join(format!("{stem}_contact.jpg"));
    let vf = format!("fps=1/{},scale=320:-1,tile=4x4", interval.max(1));
    let status = Command::new(ffmpeg)
        .creation_flags(CREATE_NO_WINDOW)
        .args(["-y", "-loglevel", "error", "-i"])
        .arg(&src)
        .args(["-vf", &vf, "-frames:v", "1"])
        .arg(&out)
        .status()
        .map_err(|e| format!("FFmpeg failed: {e}"))?;
    if !status.success() {
        return Err("Contact sheet generation failed".to_string());
    }
    Ok(out.to_string_lossy().to_string())
}

fn extract_acf_field(text: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with(&needle) {
            let rest = trimmed[needle.len()..].trim();
            if let Some(stripped) = rest.strip_prefix('"') {
                if let Some(end) = stripped.find('"') {
                    return Some(stripped[..end].to_string());
                }
            }
        }
    }
    None
}

fn is_utility_app(name: &str) -> bool {
    let l = name.to_lowercase();
    [
        "steamworks",
        "redistributable",
        "crosshair",
        "overlay",
        "wallpaper engine",
        "soundpad",
        "benchmark",
        "steam controller",
        "proton",
        "bsglauncher",
        "launcher",
        "sdk",
        "dedicated server",
    ]
    .iter()
    .any(|kw| l.contains(kw))
}

fn slug(name: &str) -> String {
    name.to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect::<String>()
        .trim_matches('_')
        .to_string()
}

fn upsert_game(list: &mut Vec<GameProfile>, profile: GameProfile) {
    if let Some(existing) = list.iter_mut().find(|g| g.id == profile.id) {
        existing.name = profile.name;
        existing.install_dir = profile.install_dir;
        if existing.cover_url.is_none() {
            existing.cover_url = profile.cover_url;
        }
        if existing.exe_name.is_empty() && !profile.exe_name.is_empty() {
            existing.exe_name = profile.exe_name;
        }
    } else {
        list.push(profile);
    }
}

#[tauri::command]
fn scan_games() -> Vec<GameProfile> {
    let cfg_path = default_config_path();
    let mut cfg = SynthClipConfig::load_or_default(Some(&cfg_path)).unwrap_or_default();

    // Remove previously auto-added utility/overlay junk and stale "dota 2 beta" IDs.
    let mut found: Vec<GameProfile> = cfg
        .games
        .into_iter()
        .filter(|g| !is_utility_app(&g.name) && g.name.to_lowercase() != "dota 2 beta")
        .collect();

    // 1. Parse real Steam appmanifest_*.acf files (exact game title + vertical CDN artwork!)
    let steam_libs = [
        r"C:\Program Files (x86)\Steam\steamapps",
        r"D:\SteamLibrary\steamapps",
        r"E:\SteamLibrary\steamapps",
    ];
    for lib in steam_libs {
        let p = Path::new(lib);
        let Ok(entries) = fs::read_dir(p) else {
            continue;
        };
        for e in entries.flatten() {
            let fname = e.file_name().to_string_lossy().to_string();
            if !fname.starts_with("appmanifest_") || !fname.ends_with(".acf") {
                continue;
            }
            let Ok(text) = fs::read_to_string(e.path()) else {
                continue;
            };
            let Some(name) = extract_acf_field(&text, "name") else {
                continue;
            };
            if is_utility_app(&name) {
                continue;
            }
            let appid = extract_acf_field(&text, "appid").unwrap_or_default();
            let installdir = extract_acf_field(&text, "installdir").unwrap_or_else(|| name.clone());
            let full_dir = p.join("common").join(installdir);
            let cover_url = match appid.as_str() {
                "4262460" => Some("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/4262460/db8e0cf43c9475b96fb9446b4908de79fcb9f619/header.jpg".to_string()),
                "3932890" => Some("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/3932890/4e3ee96a0776b20386d03290a7ad524d34d32d0e/header.jpg".to_string()),
                id if !id.is_empty() => Some(format!(
                    "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{id}/header.jpg"
                )),
                _ => None,
            };
            upsert_game(
                &mut found,
                GameProfile {
                    id: slug(&name),
                    name,
                    exe_name: String::new(),
                    install_dir: full_dir.to_string_lossy().to_string(),
                    record_enabled: true,
                    cover_url,
                },
            );
        }
    }

    // 2. Known non-Steam installs with real official / local game artwork
    let known: [(&str, &str, &str, Option<&str>); 6] = [
        (
            r"C:\Battlestate Games\Escape from Tarkov",
            "Escape from Tarkov",
            "EscapeFromTarkov.exe",
            Some("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/3932890/4e3ee96a0776b20386d03290a7ad524d34d32d0e/header.jpg"),
        ),
        (
            r"C:\Battlestate Games\Escape from Tarkov Arena",
            "Escape from Tarkov: Arena",
            "EscapeFromTarkovArena.exe",
            Some("https://arena.tarkov.com/uploads/images/normal/0e397fbb7c2cdb2bb159ebd56474e8b8.jpg"),
        ),
        (
            r"D:\Games\Battlestate Games\Escape from Tarkov",
            "Escape from Tarkov",
            "EscapeFromTarkov.exe",
            Some("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/3932890/4e3ee96a0776b20386d03290a7ad524d34d32d0e/header.jpg"),
        ),
        (
            r"C:\Program Files\Roberts Space Industries\StarCitizen",
            "Star Citizen",
            "StarCitizen.exe",
            Some("/covers/star_citizen.jpg"),
        ),
        (
            r"D:\Roberts Space Industries\StarCitizen",
            "Star Citizen",
            "StarCitizen.exe",
            Some("/covers/star_citizen.jpg"),
        ),
        (
            r"C:\Users\Dev\Documents\RuneClash",
            "RuneClash",
            "RuneClash.exe",
            Some("/covers/runeclash.jpg"),
        ),
    ];
    for (dir, name, exe, art) in known {
        if Path::new(dir).exists() {
            upsert_game(
                &mut found,
                GameProfile {
                    id: slug(name),
                    name: name.to_string(),
                    exe_name: exe.to_string(),
                    install_dir: dir.to_string(),
                    record_enabled: true,
                    cover_url: art.map(|s| s.to_string()),
                },
            );
        }
    }

    found.sort_by_key(|game| game.name.to_lowercase());
    cfg.games = found.clone();
    let _ = cfg.save_to(&cfg_path);
    found
}

#[tauri::command]
fn add_custom_game(
    name: String,
    install_dir: String,
    exe_name: String,
) -> Result<Vec<GameProfile>, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Game name is required".to_string());
    }
    let cfg_path = default_config_path();
    let mut cfg = SynthClipConfig::load_or_default(Some(&cfg_path)).unwrap_or_default();
    upsert_game(
        &mut cfg.games,
        GameProfile {
            id: slug(trimmed),
            name: trimmed.to_string(),
            exe_name: exe_name.trim().to_string(),
            install_dir: install_dir.trim().to_string(),
            record_enabled: true,
            cover_url: None,
        },
    );
    cfg.games.sort_by_key(|game| game.name.to_lowercase());
    cfg.save_to(&cfg_path)?;
    Ok(cfg.games)
}

#[tauri::command]
fn remove_game(id: String) -> Result<Vec<GameProfile>, String> {
    let cfg_path = default_config_path();
    let mut cfg = SynthClipConfig::load_or_default(Some(&cfg_path)).unwrap_or_default();
    cfg.games.retain(|g| g.id != id);
    cfg.save_to(&cfg_path)?;
    Ok(cfg.games)
}

#[derive(Serialize)]
struct GameDiskStats {
    id: String,
    game_bytes: u64,
    clips_bytes: u64,
}

fn dir_size_bytes(path: &Path, max_depth: u32) -> u64 {
    if !path.exists() {
        return 0;
    }
    if path.is_file() {
        return fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    }
    let mut total = 0u64;
    let mut stack = vec![(path.to_path_buf(), 0u32)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > max_depth {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let Ok(meta) = e.metadata() else {
                continue;
            };
            if meta.is_file() {
                total = total.saturating_add(meta.len());
            } else if meta.is_dir() {
                stack.push((e.path(), depth + 1));
            }
        }
    }
    total
}

#[tauri::command]
fn get_game_disk_stats() -> Vec<GameDiskStats> {
    let config = SynthClipConfig::load_or_default(Some(&default_config_path())).unwrap_or_default();
    let clips = list_clips();
    config
        .games
        .iter()
        .map(|g| {
            let game_bytes = if g.install_dir.trim().is_empty() {
                0
            } else {
                dir_size_bytes(Path::new(&g.install_dir), 8)
            };
            let g_lower = g.name.to_lowercase();
            let clips_bytes: u64 = clips
                .iter()
                .filter(|c| {
                    c.meta
                        .game
                        .as_deref()
                        .map(|n| n.to_lowercase().contains(&g_lower))
                        .unwrap_or(false)
                })
                .map(|c| c.meta.total_bytes)
                .sum();
            GameDiskStats {
                id: g.id.clone(),
                game_bytes,
                clips_bytes,
            }
        })
        .collect()
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Only HTTP and HTTPS links can be opened".to_string());
    }
    Command::new("explorer.exe")
        .arg(url)
        .spawn()
        .map_err(|e| format!("Failed to open URL: {e}"))?;
    Ok(())
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            get_overview,
            save_config,
            start_daemon,
            send_command,
            list_clips,
            update_clip_metadata,
            get_clip_telemetry,
            open_folder,
            open_game_clips,
            open_clip_file,
            delete_clip,
            edit_clip,
            edit_clip_advanced,
            analyze_clip_brightness,
            pick_audio_file,
            generate_contact_sheet,
            scan_games,
            add_custom_game,
            remove_game,
            get_game_disk_stats,
            open_external_url,
        ])
        .run(tauri::generate_context!())
        .expect("error while running SynthClip UI");
}

#[cfg(test)]
mod tests {
    use super::{validate_clip_directory_under, validate_clip_file};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn clip_paths_stay_inside_the_library_and_clip_folder() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp = std::env::temp_dir().join(format!(
            "synthclip-ui-path-test-{}-{stamp}",
            std::process::id()
        ));
        let root = temp.join("clips");
        let clip = root.join("Game").join("clip_1");
        let outside = temp.join("outside");
        fs::create_dir_all(&clip).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(clip.join("clip_1.meta.json"), "{}").unwrap();
        fs::write(clip.join("clip_1.mp4"), "video").unwrap();
        fs::write(outside.join("private.txt"), "private").unwrap();

        assert!(validate_clip_directory_under(&root, &clip).is_ok());
        assert!(validate_clip_directory_under(&root, &root.join("Game")).is_err());
        assert!(validate_clip_directory_under(&root, &outside).is_err());
        let clip = fs::canonicalize(&clip).unwrap();
        assert!(validate_clip_file(&clip, "clip_1.mp4").is_ok());
        assert!(validate_clip_file(&clip, "../outside/private.txt").is_err());

        fs::remove_dir_all(temp).unwrap();
    }
}
