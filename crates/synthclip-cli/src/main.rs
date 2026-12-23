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
    DumpDiscord,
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
    out.sort_by(|a, b| b.1.created_at.cmp(&a.1.created_at));
    out
}

fn find_clip(clips_dir: &Path, id: &str) -> Result<(PathBuf, ClipMeta)> {
    load_clips(clips_dir)
        .into_iter()
        .find(|(_, m)| m.id == id)
        .with_context(|| format!("Clip '{id}' not found in {}", clips_dir.display()))
}

fn analyze_telemetry(clip_dir: &Path, meta: &ClipMeta) -> (Vec<ClipMarker>, usize, f64, f32, f32) {
    let mut tags = Vec::new();
    let mut peak_vram = 0.0f64;
    let mut peak_temp = 0.0f32;
    let mut peak_ft = 0.0f32;
    let mut count = 0usize;
    let mut vram_is_high = false;

    let Some(ref tf) = meta.telemetry_file else {
        return (tags, count, peak_vram, peak_temp, peak_ft);
    };
    let path = clip_dir.join(tf);
    let Ok(file) = File::open(&path) else {
        return (tags, count, peak_vram, peak_temp, peak_ft);
    };
    for line in BufReader::new(file).lines().flatten() {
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
    (tags, count, peak_vram, peak_temp, peak_ft)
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
            let (auto_tags, telemetry_count, peak_vram_mb, peak_gpu_temp_c, peak_encode_latency_ms) =
                analyze_telemetry(&dir, &meta);
            let report = InspectReport {
                meta,
                auto_tags,
                telemetry_count,
                peak_vram_mb,
                peak_gpu_temp_c,
                peak_encode_latency_ms,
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
                        "  Peak VRAM: {:.0} MB | Peak GPU Temp: {:.0} C | Peak Encoder Latency: {:.1} ms",
                        report.peak_vram_mb, report.peak_gpu_temp_c, report.peak_encode_latency_ms
                    );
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
            output,
        } => {
            let ffmpeg = find_ffmpeg().context("ffmpeg.exe not found")?;
            let (dir, meta) = find_clip(&cfg.clips_dir, &id)?;
            let src = dir.join(&meta.video_file);
            let out = output.unwrap_or_else(|| dir.join(format!("{}_edit.mp4", meta.id)));

            let mut cmd = Command::new(ffmpeg);
            cmd.args(["-y", "-loglevel", "error"]);
            if let Some(range) = trim {
                let (s, e) = range
                    .split_once('-')
                    .context("Use --trim START-END (e.g. 00:10-00:40)")?;
                let start = parse_time_to_secs(s)?;
                let end = parse_time_to_secs(e)?;
                cmd.args(["-ss", &format!("{start:.2}"), "-to", &format!("{end:.2}")]);
            }
            cmd.arg("-i").arg(&src);
            if let Some(m) = music {
                if !m.exists() {
                    bail!("Music file not found: {}", m.display());
                }
                cmd.arg("-i").arg(&m);
                if audio_stream_count(&src) > 0 {
                    cmd.args([
                        "-filter_complex",
                        "[0:a:0]volume=1.0[original];[1:a:0]volume=0.20[music];[original][music]amix=inputs=2:duration=first:dropout_transition=2[aout]",
                        "-map", "0:v:0", "-map", "[aout]", "-c:v", "copy", "-c:a", "aac",
                    ]);
                } else {
                    cmd.args([
                        "-map", "0:v:0", "-map", "1:a:0", "-c:v", "copy", "-c:a", "aac",
                    ]);
                }
            } else {
                cmd.args(["-c", "copy"]);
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
            DaemonAction::DumpDiscord => {
                send_daemon_command("dump_discord").map_err(anyhow::Error::msg)?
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
