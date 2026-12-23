//! `synthclip` — AI-Native CLI Bridge, Telemetry Auto-Tagger, FFmpeg Wrapper & Fireshare Uploader.

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde::Serialize;
use std::fs::{self, File};
use std::io::Read;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use synthclip_common::{
    default_config_path, find_ffmpeg, read_daemon_status, send_daemon_command, ClipMarker,
    ClipMeta, SynthClipConfig, TelemetrySample,
};

#[derive(Parser)]
#[command(name = "synthclip", about = "SynthClip AI-native CLI bridge")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// List recent saved clips.
    List {
        #[arg(long, default_value_t = 20)]
        recent: usize,
        #[arg(long)]
        json: bool,
    },
    /// Inspect clip metadata, bookmarks, and auto-tagged telemetry spikes.
    Inspect {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Generate a low-res contact sheet of frames via FFmpeg.
    Frames {
        id: String,
        #[arg(long, default_value_t = 5)]
        interval: u32,
    },
    /// Trim, mix music, or remux a clip using FFmpeg.
    Edit {
        id: String,
        /// Time range in seconds or MM:SS-MM:SS (e.g. 00:10-00:40).
        #[arg(long)]
        trim: Option<String>,
        /// Optional background music file to mix in.
        #[arg(long)]
        music: Option<PathBuf>,
        /// Mute a named audio lane, for example `Discord` or `Microphone`.
        #[arg(long = "mute-track")]
        mute_tracks: Vec<String>,
        /// Set a named lane volume from 0 to 2, for example `Discord=0.5`.
        #[arg(long = "track-volume")]
        track_volumes: Vec<String>,
        /// Replace a time range: `Discord@00:10-00:12@silence|beep|quack`.
        #[arg(long = "censor")]
        censor_ranges: Vec<String>,
        /// Background music volume from 0 to 2 (default 0.2).
        #[arg(long, default_value_t = 0.2)]
        music_volume: f64,
        /// Output MP4 path (defaults to `<clip_dir>/<id>_edit.mp4`).
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Upload a clip to your self-hosted Fireshare server (copies embed URL).
    Publish {
        file: PathBuf,
        /// Override Fireshare server URL.
        #[arg(long)]
        server: Option<String>,
        /// Optional upload token / password via env `FIRESHARE_API_KEY`.
        #[arg(long)]
        token: Option<String>,
    },
    /// Send a control command to the running synthclip-daemon.
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },
}

#[derive(Subcommand)]
enum DaemonAction {
    Status,
    Save,
    Bookmark,
    TagIssue,
    ToggleMic,
    ToggleManual,
    RecoverOrphans,
    DiscardOrphans,
    Quit,
}

#[derive(Serialize)]
struct InspectReport {
    meta: ClipMeta,
    auto_tags: Vec<ClipMarker>,
    telemetry_count: usize,
    peak_vram_mb: f64,
    peak_gpu_temp_c: f32,
    peak_encode_latency_ms: f32,
    peak_game_frame_time_ms: f32,
    audio_peaks: Vec<AudioPeak>,
}

#[derive(Debug, Serialize)]
struct AudioPeak {
    track: String,
    offset_seconds: f64,
    peak_dbfs: f32,
}

fn load_clips(clips_dir: &Path) -> Vec<(PathBuf, ClipMeta)> {
    let mut out = Vec::new();
    let mut dirs = vec![clips_dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            if !path
                .file_name()
                .and_then(|x| x.to_str())
                .is_some_and(|x| x.ends_with(".meta.json"))
            {
                continue;
            }
            if let Ok(text) = fs::read_to_string(&path) {
                if let Ok(meta) = serde_json::from_str::<ClipMeta>(&text) {
                    if let Some(parent) = path.parent() {
                        out.push((parent.to_path_buf(), meta));
                    }
                }
            }
        }
    }
    out.sort_by_key(|(_, meta)| std::cmp::Reverse(meta.created_at));
    out
}

fn find_clip(clips_dir: &Path, id: &str) -> Result<(PathBuf, ClipMeta)> {
    load_clips(clips_dir)
        .into_iter()
        .find(|(_, m)| m.id == id)
        .with_context(|| format!("Clip '{id}' not found in {}", clips_dir.display()))
}

fn analyze_telemetry(
    clip_dir: &Path,
    meta: &ClipMeta,
) -> (Vec<ClipMarker>, usize, f64, f32, f32, f32) {
    let mut tags = Vec::new();
    let mut peak_vram = 0.0f64;
    let mut peak_temp = 0.0f32;
    let mut peak_ft = 0.0f32;
    let mut peak_game_frame_time = 0.0f32;
    let mut count = 0usize;
    let mut vram_is_high = false;

    let Some(ref tf) = meta.telemetry_file else {
        return (
            tags,
            count,
            peak_vram,
            peak_temp,
            peak_ft,
            peak_game_frame_time,
        );
    };
    let path = clip_dir.join(tf);
    let Ok(file) = File::open(&path) else {
        return (
            tags,
            count,
            peak_vram,
            peak_temp,
            peak_ft,
            peak_game_frame_time,
        );
    };
    for line in BufReader::new(file).lines().map_while(|line| line.ok()) {
        if let Ok(s) = serde_json::from_str::<TelemetrySample>(&line) {
            count += 1;
            if s.vram_used_mb > peak_vram {
                peak_vram = s.vram_used_mb;
            }
            if s.gpu_temp_c > peak_temp {
                peak_temp = s.gpu_temp_c;
            }
            if s.encode_latency_ms > peak_ft {
                peak_ft = s.encode_latency_ms;
            }
            if let Some(frame_time) = s.game_frame_time_ms {
                peak_game_frame_time = peak_game_frame_time.max(frame_time);
                if frame_time > 50.0 {
                    tags.push(ClipMarker {
                        offset_seconds: s.offset_seconds,
                        kind: "frame_time_spike".to_string(),
                        note: format!("Game frame time {:.1} ms exceeded 50 ms", frame_time),
                    });
                }
            }
            let vram_high_now = s.vram_used_mb >= 9500.0;
            if vram_high_now && !vram_is_high {
                tags.push(ClipMarker {
                    offset_seconds: s.offset_seconds,
                    kind: "vram_high".to_string(),
                    note: format!("VRAM >= 9.5 GB ({:.1} MB)", s.vram_used_mb),
                });
            }
            vram_is_high = vram_high_now;
        }
    }
    (
        tags,
        count,
        peak_vram,
        peak_temp,
        peak_ft,
        peak_game_frame_time,
    )
}

fn parse_audio_peak_output(output: &str, track: &str) -> Vec<AudioPeak> {
    let mut timestamp = None;
    let mut peaks = Vec::new();
    for line in output.lines() {
        if let Some(value) = line.split("pts_time:").nth(1) {
            timestamp = value.split_whitespace().next().and_then(|v| v.parse().ok());
        } else if let Some(value) = line.split("lavfi.astats.Overall.Peak_level=").nth(1) {
            if let (Some(offset_seconds), Ok(peak_dbfs)) = (timestamp, value.trim().parse()) {
                peaks.push(AudioPeak {
                    track: track.to_string(),
                    offset_seconds,
                    peak_dbfs,
                });
            }
        }
    }

    peaks.sort_by(|a, b| b.peak_dbfs.total_cmp(&a.peak_dbfs));
    let mut spaced = Vec::new();
    for peak in peaks {
        if spaced.iter().all(|previous: &AudioPeak| {
            (previous.offset_seconds - peak.offset_seconds).abs() >= 2.0
        }) {
            spaced.push(peak);
            if spaced.len() == 5 {
                break;
            }
        }
    }
    spaced.sort_by(|a, b| a.offset_seconds.total_cmp(&b.offset_seconds));
    spaced
}

fn analyze_audio_peaks(path: &Path, meta: &ClipMeta) -> Vec<AudioPeak> {
    let Some(ffmpeg) = find_ffmpeg() else {
        return Vec::new();
    };
    let stream_count = audio_stream_count(path);
    let mut peaks = Vec::new();
    for stream_index in 0..stream_count {
        let track = meta
            .tracks
            .get(stream_index)
            .map(|track| track.label.clone())
            .unwrap_or_else(|| format!("Audio {}", stream_index + 1));
        let output = Command::new(&ffmpeg)
            .creation_flags(0x0800_0000)
            .args(["-hide_banner", "-loglevel", "info", "-i"])
            .arg(path)
            .args([
                "-map",
                &format!("0:a:{stream_index}"),
                "-af",
                "asetnsamples=n=48000:p=1,astats=metadata=1:reset=1,ametadata=print:key=lavfi.astats.Overall.Peak_level",
                "-f",
                "null",
                "NUL",
            ])
            .output();
        let Ok(output) = output else {
            continue;
        };
        if output.status.success() {
            peaks.extend(parse_audio_peak_output(
                &String::from_utf8_lossy(&output.stderr),
                &track,
            ));
        }
    }
    peaks
}

fn parse_time_to_secs(s: &str) -> Result<f64> {
    let trimmed = s.trim();
    if let Some((m, sec)) = trimmed.split_once(':') {
        let mins: f64 = m.parse().context("Invalid minutes")?;
        let secs: f64 = sec.parse().context("Invalid seconds")?;
        Ok(mins * 60.0 + secs)
    } else {
        trimmed.parse::<f64>().context("Invalid time value")
    }
}

fn find_track_index(meta: &ClipMeta, name: &str) -> Result<usize> {
    meta.tracks
        .iter()
        .position(|track| track.label.eq_ignore_ascii_case(name.trim()))
        .with_context(|| {
            format!(
                "Track '{name}' not found. Available tracks: {}",
                meta.tracks
                    .iter()
                    .map(|track| track.label.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}

fn audio_stream_count(path: &Path) -> usize {
    let Some(ffprobe) = synthclip_common::find_ffprobe() else {
        return 0;
    };
    Command::new(ffprobe)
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
        .arg(path)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count()
        })
        .unwrap_or(0)
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let cfg = SynthClipConfig::load_or_default(Some(&default_config_path())).unwrap_or_default();

    match cli.command {
        Commands::List { recent, json } => {
            let clips: Vec<_> = load_clips(&cfg.clips_dir)
                .into_iter()
                .take(recent)
                .collect();
            if json {
                let metas: Vec<_> = clips.into_iter().map(|(_, m)| m).collect();
                println!("{}", serde_json::to_string_pretty(&metas)?);
            } else if clips.is_empty() {
                println!("No saved clips yet in {}", cfg.clips_dir.display());
            } else {
                for (_, m) in clips {
                    println!(
                        "{}  {:>6.1}s  {}x{}@{}  {}  {:.1} MB  {}",
                        m.id,
                        m.duration_seconds,
                        m.width,
                        m.height,
                        m.fps,
                        m.codec.as_str().to_uppercase(),
                        m.total_bytes as f64 / (1024.0 * 1024.0),
                        m.game.unwrap_or_else(|| "Desktop".to_string())
                    );
                }
            }
        }
        Commands::Inspect { id, json } => {
            let (dir, meta) = find_clip(&cfg.clips_dir, &id)?;
            let (
                auto_tags,
                telemetry_count,
                peak_vram_mb,
                peak_gpu_temp_c,
                peak_encode_latency_ms,
                peak_game_frame_time_ms,
            ) = analyze_telemetry(&dir, &meta);
            let audio_peaks = analyze_audio_peaks(&dir.join(&meta.video_file), &meta);
            let report = InspectReport {
                meta,
                auto_tags,
                telemetry_count,
                peak_vram_mb,
                peak_gpu_temp_c,
                peak_encode_latency_ms,
                peak_game_frame_time_ms,
                audio_peaks,
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!("Clip: {} ({})", report.meta.id, report.meta.video_file);
                println!(
                    "  {}x{}@{}fps {} | {:.1}s | {:.2} MB | raw_annex_b={}",
                    report.meta.width,
                    report.meta.height,
                    report.meta.fps,
                    report.meta.codec.as_str().to_uppercase(),
                    report.meta.duration_seconds,
                    report.meta.total_bytes as f64 / (1024.0 * 1024.0),
                    report.meta.raw_annex_b
                );
                println!(
                    "  Bookmarks: {} | Hardware Tags: {} | Telemetry Samples: {}",
                    report.meta.bookmarks.len(),
                    report.meta.hardware_tags.len(),
                    report.telemetry_count
                );
                if report.telemetry_count > 0 {
                    println!(
                        "  Peak VRAM: {:.0} MB | Peak GPU Temp: {:.0} C | Peak Encoder Latency: {:.1} ms | Peak Game Frame Time: {:.1} ms",
                        report.peak_vram_mb, report.peak_gpu_temp_c, report.peak_encode_latency_ms, report.peak_game_frame_time_ms
                    );
                }
                if !report.audio_peaks.is_empty() {
                    println!("  Loud audio moments (top peaks, dBFS):");
                    for peak in &report.audio_peaks {
                        println!(
                            "    {} @ {:.1}s: {:.1} dBFS",
                            peak.track, peak.offset_seconds, peak.peak_dbfs
                        );
                    }
                }
                for tag in &report.auto_tags {
                    println!(
                        "  [AUTO @ {:.1}s] {}: {}",
                        tag.offset_seconds, tag.kind, tag.note
                    );
                }
            }
        }
        Commands::Frames { id, interval } => {
            let ffmpeg = find_ffmpeg()
                .context("ffmpeg.exe not found (expected in D:\\SynthClip\\tools\\ffmpeg\\bin)")?;
            let (dir, meta) = find_clip(&cfg.clips_dir, &id)?;
            let src = dir.join(&meta.video_file);
            let out = dir.join(format!("{}_contact.jpg", meta.id));
            let vf = format!("fps=1/{},scale=320:-1,tile=4x4", interval.max(1));
            let status = Command::new(ffmpeg)
                .args(["-y", "-loglevel", "error", "-i"])
                .arg(&src)
                .args(["-vf", &vf, "-frames:v", "1"])
                .arg(&out)
                .status()?;
            if !status.success() {
                bail!("FFmpeg failed to generate contact sheet");
            }
            println!("{}", out.display());
        }
        Commands::Edit {
            id,
            trim,
            music,
            mute_tracks,
            track_volumes,
            censor_ranges,
            music_volume,
            output,
        } => {
            let ffmpeg = find_ffmpeg().context("ffmpeg.exe not found")?;
            let (dir, meta) = find_clip(&cfg.clips_dir, &id)?;
            let src = dir.join(&meta.video_file);
            let out = output.unwrap_or_else(|| dir.join(format!("{}_edit.mp4", meta.id)));

            let trim_range = trim
                .as_deref()
                .map(|range| {
                    let (start, end) = range
                        .split_once('-')
                        .context("Use --trim START-END (e.g. 00:10-00:40)")?;
                    let start = parse_time_to_secs(start)?;
                    let end = parse_time_to_secs(end)?;
                    if !start.is_finite() || !end.is_finite() || start < 0.0 || end <= start {
                        bail!("Trim end must be after its non-negative start");
                    }
                    Ok((start, end))
                })
                .transpose()?;

            let stream_count = audio_stream_count(&src);
            let mut muted = Vec::new();
            for name in &mute_tracks {
                muted.push(find_track_index(&meta, name)?);
            }
            let mut volumes = std::collections::HashMap::new();
            for spec in &track_volumes {
                let (name, value) = spec
                    .split_once('=')
                    .context("Use --track-volume TRACK=0.5")?;
                let value: f64 = value.parse().context("Track volume must be a number")?;
                if !(0.0..=2.0).contains(&value) {
                    bail!("Track volume must be between 0 and 2");
                }
                volumes.insert(find_track_index(&meta, name)?, value);
            }
            let mut censor_by_track: std::collections::HashMap<usize, Vec<(f64, f64, String)>> =
                std::collections::HashMap::new();
            for spec in &censor_ranges {
                let mut parts = spec.split('@');
                let track_name = parts.next().unwrap_or_default();
                let range = parts
                    .next()
                    .context("Use --censor 'Discord@00:10-00:12@beep'")?;
                let replacement = parts.next().unwrap_or("silence").to_ascii_lowercase();
                if parts.next().is_some()
                    || !["silence", "beep", "quack"].contains(&replacement.as_str())
                {
                    bail!("Censor replacement must be silence, beep, or quack");
                }
                let (start, end) = range
                    .split_once('-')
                    .context("Censor range must be START-END")?;
                let start = parse_time_to_secs(start)?;
                let end = parse_time_to_secs(end)?;
                if !start.is_finite() || !end.is_finite() || start < 0.0 || end <= start {
                    bail!("Censor range end must be after its start");
                }
                // Censor ranges use source-clip timestamps. Translate them into the
                // trimmed output timeline and omit ranges outside the selected trim.
                let (trim_start, trim_end) = trim_range.unwrap_or((0.0, f64::INFINITY));
                let start = start.max(trim_start);
                let end = end.min(trim_end);
                if end <= start {
                    continue;
                }
                let index = find_track_index(&meta, track_name)?;
                censor_by_track.entry(index).or_default().push((
                    start - trim_start,
                    end - trim_start,
                    replacement,
                ));
            }
            let mut cmd = Command::new(ffmpeg);
            cmd.creation_flags(0x0800_0000);
            cmd.args(["-y", "-loglevel", "error"]);
            if let Some((start, end)) = trim_range {
                cmd.args(["-ss", &format!("{start:.2}"), "-to", &format!("{end:.2}")]);
            }
            cmd.arg("-i").arg(&src);
            let has_music = music.is_some();
            if let Some(m) = music.as_ref() {
                if !m.exists() {
                    bail!("Music file not found: {}", m.display());
                }
                cmd.args(["-stream_loop", "-1", "-i"]).arg(m);
            }
            let mut filters = Vec::new();
            let mut mix_labels = Vec::new();
            for index in 0..stream_count {
                if muted.contains(&index) {
                    continue;
                }
                let label = format!("track{index}");
                let mut chain = vec![format!(
                    "volume={:.3}",
                    volumes.get(&index).copied().unwrap_or(1.0)
                )];
                for (range_index, (start, end, replacement)) in censor_by_track
                    .get(&index)
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    chain.push(format!(
                        "volume=0:enable='between(t\\,{start:.3}\\,{end:.3})'"
                    ));
                    if replacement == "beep" || replacement == "quack" {
                        let source_label = format!("replacement{index}_{range_index}");
                        let delay_ms = (start * 1000.0).round() as u64;
                        let duration = (end - start).clamp(0.08, 0.5);
                        if replacement == "beep" {
                            filters.push(format!(
                                "sine=frequency=880:sample_rate=48000:duration={duration:.3},volume=0.2,adelay={delay_ms}|{delay_ms}[{source_label}]"
                            ));
                        } else {
                            filters.push(format!(
                                "aevalsrc=0.18*(sin(2*PI*(520*t-460*t*t))+0.48*sin(2*PI*(1040*t-920*t*t))+0.2*sin(2*PI*(1560*t-1380*t*t))):s=48000:d={duration:.3},afade=t=in:st=0:d=0.01,afade=t=out:st={:.3}:d=0.08,adelay={delay_ms}|{delay_ms}[{source_label}]",
                                (duration - 0.08).max(0.0)
                            ));
                        }
                        mix_labels.push(format!("[{source_label}]"));
                    }
                }
                filters.push(format!("[0:a:{index}]{}[{label}]", chain.join(",")));
                mix_labels.push(format!("[{label}]"));
            }
            if has_music {
                if !(0.0..=2.0).contains(&music_volume) {
                    bail!("Music volume must be between 0 and 2");
                }
                filters.push(format!("[1:a:0]volume={music_volume:.3}[music]"));
                mix_labels.push("[music]".to_string());
            }
            cmd.args(["-map", "0:v:0", "-c:v", "copy"]);
            if mix_labels.is_empty() {
                cmd.arg("-an");
            } else {
                if mix_labels.len() == 1 {
                    filters.push(format!("{}anull[aout]", mix_labels[0]));
                } else {
                    filters.push(format!(
                        "{}amix=inputs={}:duration=first:dropout_transition=2[aout]",
                        mix_labels.join(""),
                        mix_labels.len()
                    ));
                }
                cmd.args(["-filter_complex", &filters.join(";")])
                    .args(["-map", "[aout]", "-c:a", "aac", "-b:a", "192k"]);
            }
            cmd.args(["-movflags", "+faststart"]).arg(&out);
            let status = cmd.status()?;
            if !status.success() {
                bail!("FFmpeg edit command failed");
            }
            println!("{}", out.display());
        }
        Commands::Publish {
            file,
            server,
            token,
        } => {
            let base = server.unwrap_or(cfg.fireshare_url);
            if !file.exists() {
                bail!("File not found: {}", file.display());
            }
            let api_token = token.or_else(|| std::env::var("FIRESHARE_API_KEY").ok());
            let video_id = fireshare_video_id(&file)?;
            let mut curl = Command::new("curl.exe");
            curl.args(["-sS", "-f", "-X", "POST"]);
            if let Some(tok) = api_token.as_deref() {
                curl.args(["-H", &format!("Authorization: Bearer {tok}")]);
            }
            curl.args(["-F", &format!("file=@{}", file.display())])
                .arg(format!("{}/api/upload/token", base.trim_end_matches('/')));
            let output = curl
                .output()
                .context("Failed to execute curl.exe for upload")?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                bail!("Fireshare upload failed (check FIRESHARE_API_KEY / auth): {stderr}");
            }
            let resp = String::from_utf8_lossy(&output.stdout);
            let value: serde_json::Value = serde_json::from_str(&resp)
                .context("Fireshare upload returned an unexpected response")?;
            let filename = value
                .get("filename")
                .and_then(|v| v.as_str())
                .unwrap_or("clip");
            let folder = value
                .get("folder")
                .and_then(|v| v.as_str())
                .unwrap_or("uploads");
            let share_url = value
                .get("url")
                .and_then(|v| v.as_str())
                .map(|path| {
                    if path.starts_with("http://") || path.starts_with("https://") {
                        path.to_string()
                    } else {
                        format!("{}{}", base.trim_end_matches('/'), path)
                    }
                })
                .or_else(|| Some(format!("{}/w/{video_id}", base.trim_end_matches('/'))));
            if let Some(url) = share_url {
                if let Some(parent) = file.parent() {
                    if let Ok(entries) = fs::read_dir(parent) {
                        for entry in entries.flatten() {
                            let meta_path = entry.path();
                            if !meta_path
                                .file_name()
                                .and_then(|name| name.to_str())
                                .is_some_and(|name| name.ends_with(".meta.json"))
                            {
                                continue;
                            }
                            if let Ok(text) = fs::read_to_string(&meta_path) {
                                if let Ok(mut meta) = serde_json::from_str::<ClipMeta>(&text) {
                                    meta.published_url = Some(url.clone());
                                    if let Ok(serialized) = serde_json::to_string_pretty(&meta) {
                                        let _ = fs::write(meta_path, serialized);
                                    }
                                    break;
                                }
                            }
                        }
                    }
                }
                let _ = Command::new("powershell.exe")
                    .args([
                        "-NoProfile",
                        "-NonInteractive",
                        "-Command",
                        "Set-Clipboard -Value $args[0]",
                        &url,
                    ])
                    .creation_flags(0x0800_0000)
                    .status();
                println!("Uploaded {filename} to {folder}: {url}");
            } else {
                println!("Uploaded {filename} to {folder}; Fireshare is scanning it now. Response: {resp}");
            }
        }
        Commands::Daemon { action } => match action {
            DaemonAction::Status => match read_daemon_status() {
                Some(s) => println!("{}", serde_json::to_string_pretty(&s)?),
                None => println!("{{\"running\":false,\"state\":\"stopped\"}}"),
            },
            DaemonAction::Save => send_daemon_command("save").map_err(anyhow::Error::msg)?,
            DaemonAction::Bookmark => {
                send_daemon_command("bookmark").map_err(anyhow::Error::msg)?
            }
            DaemonAction::TagIssue => {
                send_daemon_command("tag_issue").map_err(anyhow::Error::msg)?
            }
            DaemonAction::ToggleMic => {
                send_daemon_command("toggle_mic").map_err(anyhow::Error::msg)?
            }
            DaemonAction::ToggleManual => {
                send_daemon_command("toggle_manual").map_err(anyhow::Error::msg)?
            }
            DaemonAction::RecoverOrphans => {
                send_daemon_command("recover_orphans").map_err(anyhow::Error::msg)?
            }
            DaemonAction::DiscardOrphans => {
                send_daemon_command("discard_orphans").map_err(anyhow::Error::msg)?
            }
            DaemonAction::Quit => send_daemon_command("quit").map_err(anyhow::Error::msg)?,
        },
    }

    Ok(())
}

fn fireshare_video_id(path: &Path) -> Result<String> {
    let mut file =
        File::open(path).with_context(|| format!("Failed to open {}", path.display()))?;
    let mut bytes = vec![0; 16 * 1024 * 1024];
    let mut used = 0;
    while used < bytes.len() {
        let count = file.read(&mut bytes[used..])?;
        if count == 0 {
            break;
        }
        used += count;
    }
    bytes.truncate(used);
    Ok(format!("{:032x}", xxhash_rust::xxh3::xxh3_128(&bytes)))
}

#[cfg(test)]
mod tests {
    use super::parse_audio_peak_output;

    #[test]
    fn audio_peak_parser_returns_spaced_loud_moments() {
        let output = "[Parsed_ametadata_1] frame:0 pts:0 pts_time:0.000000\n[Parsed_ametadata_1] lavfi.astats.Overall.Peak_level=-24.0\n[Parsed_ametadata_1] frame:1 pts:48000 pts_time:1.000000\n[Parsed_ametadata_1] lavfi.astats.Overall.Peak_level=-2.0\n[Parsed_ametadata_1] frame:2 pts:96000 pts_time:2.000000\n[Parsed_ametadata_1] lavfi.astats.Overall.Peak_level=-1.0\n[Parsed_ametadata_1] frame:3 pts:144000 pts_time:3.000000\n[Parsed_ametadata_1] lavfi.astats.Overall.Peak_level=-12.0\n[Parsed_ametadata_1] frame:4 pts:192000 pts_time:4.000000\n[Parsed_ametadata_1] lavfi.astats.Overall.Peak_level=-3.0";
        let peaks = parse_audio_peak_output(output, "Discord");
        assert_eq!(peaks.len(), 3);
        assert_eq!(peaks[1].offset_seconds, 2.0);
        assert_eq!(peaks[1].peak_dbfs, -1.0);
        assert_eq!(peaks[1].track, "Discord");
    }
}
