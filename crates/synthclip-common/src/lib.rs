use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Video codec used by NVENC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    #[default]
    H264,
    Hevc,
}

impl Codec {
    pub fn extension(self) -> &'static str {
        match self {
            Codec::H264 => "h264",
            Codec::Hevc => "hevc",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Codec::H264 => "h264",
            Codec::Hevc => "hevc",
        }
    }
}

/// Fast NVENC silicon presets (P1 = fastest, P4 = balanced low-latency).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum NvencPreset {
    P1,
    P2,
    #[default]
    P3,
    P4,
}

impl NvencPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            NvencPreset::P1 => "p1",
            NvencPreset::P2 => "p2",
            NvencPreset::P3 => "p3",
            NvencPreset::P4 => "p4",
        }
    }
}

/// Per-game profile for auto-record / ignore and artwork.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameProfile {
    pub id: String,
    pub name: String,
    pub exe_name: String,
    pub install_dir: String,
    pub record_enabled: bool,
    pub cover_url: Option<String>,
}

/// Daemon configuration persisted as TOML at `D:\SynthClip\config.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SynthClipConfig {
    pub codec: Codec,
    pub preset: NvencPreset,
    /// Output encode width (0 = match captured monitor native width).
    pub width: u32,
    /// Output encode height (0 = match captured monitor native height).
    pub height: u32,
    pub fps: u32,
    /// Average bitrate in kilobits per second.
    pub bitrate_kbps: u32,
    /// Duration of each segmented ring-buffer chunk in seconds.
    pub segment_seconds: u32,
    /// Rolling replay buffer window in seconds.
    pub replay_buffer_seconds: u32,
    /// DXGI monitor output index (0 = primary monitor).
    pub monitor_index: u32,
    /// Directory on secondary NVMe for rolling chunks.
    pub buffer_dir: PathBuf,
    /// Directory for saved clips and sidecar metadata.
    pub clips_dir: PathBuf,
    /// Play subtle hotkey audio chimes.
    pub chimes_enabled: bool,
    /// Log performance summary every N seconds (0 = disabled).
    pub stats_interval_seconds: u32,
    /// Alt-Tab Privacy Shield: pause capturing new frames when game loses focus.
    pub privacy_shield_enabled: bool,
    /// Optional 1 Hz hardware telemetry sidecar (`.telemetry.jsonl`).
    pub telemetry_enabled: bool,
    /// Automatically suggest/apply low-light gamma boost for dark clips in editor.
    pub auto_low_light_filter: bool,
    /// Seconds to keep the rolling ring buffer frozen after a game closes/crashes.
    pub crash_grace_seconds: u32,
    /// Self-hosted Fireshare server URL for clip uploads.
    pub fireshare_url: String,
    /// Optional Fireshare username for uploads.
    pub fireshare_username: String,
    /// Discovered / configured game profiles.
    pub games: Vec<GameProfile>,
}

impl Default for SynthClipConfig {
    fn default() -> Self {
        Self {
            codec: Codec::H264,
            preset: NvencPreset::P3,
            width: 1920,
            height: 1080,
            fps: 60,
            bitrate_kbps: 16_000,
            segment_seconds: 5,
            replay_buffer_seconds: 120,
            monitor_index: 0,
            buffer_dir: PathBuf::from(r"D:\SynthClip\buffer"),
            clips_dir: PathBuf::from(r"D:\SynthClip\clips"),
            chimes_enabled: true,
            stats_interval_seconds: 10,
            privacy_shield_enabled: false,
            telemetry_enabled: true,
            auto_low_light_filter: false,
            crash_grace_seconds: 300,
            fireshare_url: "https://synthclip.158-101-88-35.sslip.io".to_string(),
            fireshare_username: "admin".to_string(),
            games: Vec::new(),
        }
    }
}

impl SynthClipConfig {
    pub fn load_or_default(path: Option<&Path>) -> Result<Self, String> {
        let Some(p) = path else {
            return Ok(Self::default());
        };
        if !p.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(p)
            .map_err(|e| format!("Failed to read config {}: {e}", p.display()))?;
        toml::from_str(&text)
            .map_err(|e| format!("Failed to parse TOML config {}: {e}", p.display()))
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create config dir {}: {e}", parent.display()))?;
        }
        let text = self.to_toml_pretty()?;
        std::fs::write(path, text)
            .map_err(|e| format!("Failed to write config {}: {e}", path.display()))
    }

    pub fn to_toml_pretty(&self) -> Result<String, String> {
        toml::to_string_pretty(self).map_err(|e| format!("Failed to serialize config: {e}"))
    }
}

/// Shared default directories on Windows.
pub fn default_root_dir() -> PathBuf {
    let d_root = PathBuf::from(r"D:\SynthClip");
    if Path::new(r"D:\").exists() {
        d_root
    } else {
        PathBuf::from(r"C:\SynthClip")
    }
}

pub fn default_config_path() -> PathBuf {
    default_root_dir().join("config.toml")
}

pub fn default_status_path() -> PathBuf {
    default_root_dir().join("status.json")
}

pub fn default_cmd_dir() -> PathBuf {
    default_root_dir().join("cmd")
}

pub fn default_logs_dir() -> PathBuf {
    default_root_dir().join("logs")
}

pub fn default_discord_buffer_dir() -> PathBuf {
    default_root_dir().join("discord_buffer")
}

/// Locates `ffmpeg.exe` (checks `D:\SynthClip\tools\ffmpeg\bin`, then PATH).
pub fn find_ffmpeg() -> Option<PathBuf> {
    let candidates = [
        default_root_dir()
            .join("tools")
            .join("ffmpeg")
            .join("bin")
            .join("ffmpeg.exe"),
        PathBuf::from(r"C:\SynthClip\tools\ffmpeg\bin\ffmpeg.exe"),
    ];
    for c in candidates {
        if c.exists() {
            return Some(c);
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("ffmpeg.exe");
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Locates `ffprobe.exe` alongside `ffmpeg.exe` or in PATH.
pub fn find_ffprobe() -> Option<PathBuf> {
    if let Some(ff) = find_ffmpeg() {
        let sibling = ff.with_file_name("ffprobe.exe");
        if sibling.exists() {
            return Some(sibling);
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("ffprobe.exe");
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Locate the optional PresentMon ETW collector used for per-game frame timing.
pub fn find_presentmon() -> Option<PathBuf> {
    let mut candidates = vec![PathBuf::from(
        r"D:\SynthClip\tools\PresentMon-2.6.1-x64.exe",
    )];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            candidates.push(parent.join("PresentMon-2.6.1-x64.exe"));
            candidates.push(parent.join("tools").join("PresentMon-2.6.1-x64.exe"));
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path).map(|dir| dir.join("PresentMon.exe")));
    }
    candidates.into_iter().find(|path| path.is_file())
}

/// Describes one audio track stored alongside a clip.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackMeta {
    pub index: u32,
    pub label: String,
    pub source_process: Option<String>,
}

/// Timestamped user bookmark or auto-tag.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipMarker {
    pub offset_seconds: f64,
    pub kind: String,
    pub note: String,
}

/// One line of `<clip_id>.telemetry.jsonl` (1 Hz hardware telemetry).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetrySample {
    pub ts: DateTime<Utc>,
    pub offset_seconds: f64,
    pub vram_used_mb: f64,
    pub vram_total_mb: f64,
    pub gpu_util_pct: f32,
    pub gpu_temp_c: f32,
    pub cpu_pct: f32,
    pub ram_used_mb: f64,
    #[serde(default)]
    pub game_frame_time_ms: Option<f32>,
    #[serde(alias = "frame_time_ms")]
    pub encode_latency_ms: f32,
}

/// Sidecar `<id>.meta.json` stored next to every saved clip.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipMeta {
    pub id: String,
    /// User-facing name. Older clips may omit this and fall back to `id`.
    #[serde(default)]
    pub display_name: Option<String>,
    /// Logical library folder, using `/` for nested folders.
    #[serde(default)]
    pub folder: String,
    pub game: Option<String>,
    pub created_at: DateTime<Utc>,
    pub codec: Codec,
    pub preset: NvencPreset,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub duration_seconds: f64,
    pub total_frames: u64,
    pub total_bytes: u64,
    pub segment_count: usize,
    pub video_file: String,
    pub tracks: Vec<TrackMeta>,
    pub bookmarks: Vec<ClipMarker>,
    pub hardware_tags: Vec<ClipMarker>,
    /// True when the bitstream is raw Annex-B elementary stream (not yet muxed to MP4/MKV).
    pub raw_annex_b: bool,
    /// Optional uploaded Fireshare URL.
    #[serde(default)]
    pub published_url: Option<String>,
    /// Optional telemetry JSONL filename inside the clip folder.
    #[serde(default)]
    pub telemetry_file: Option<String>,
    /// Confirms zero-copy NVENC hard rules were active.
    pub zero_copy_d3d11: bool,
    pub lookahead_disabled: bool,
    pub pvt_aq_disabled: bool,
}

/// Metadata for a single 5–10s ring-buffer chunk on disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SegmentMeta {
    pub index: u64,
    pub file_name: String,
    pub created_at: DateTime<Utc>,
    pub duration_seconds: f64,
    pub frame_count: u64,
    pub byte_size: u64,
}

/// Live daemon status written periodically to `D:\SynthClip\status.json`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DaemonStatus {
    pub running: bool,
    pub pid: u32,
    pub updated_at: String,
    pub state: String, // "recording" | "manual" | "privacy_paused" | "stopped"
    pub fps: f64,
    pub encode_ms: f64,
    pub bitrate_mbps: f64,
    pub ram_mb: f64,
    pub vram_used_mb: f64,
    pub vram_total_mb: f64,
    pub gpu_util_pct: f32,
    pub gpu_temp_c: f32,
    pub cpu_pct: f32,
    pub active_segments: usize,
    pub buffer_seconds: f64,
    pub dropped_ticks: u64,
    pub mic_muted: bool,
    pub manual_recording: bool,
    pub privacy_shield_active: bool,
    pub pending_bookmarks: usize,
    pub pending_hardware_tags: usize,
    pub orphaned_segments: usize,
    pub last_saved_clip: Option<String>,
    pub last_error: Option<String>,
    pub active_window_title: String,
    pub codec: String,
    pub preset: String,
    pub resolution: String,
}

/// Writes a simple command file into `D:\SynthClip\cmd\` for the running daemon.
pub fn send_daemon_command(cmd: &str) -> Result<(), String> {
    let dir = default_cmd_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create cmd dir {}: {e}", dir.display()))?;
    let stamp = Utc::now().timestamp_nanos_opt().unwrap_or(0);
    let path = dir.join(format!("{stamp}_{cmd}.cmd"));
    std::fs::write(&path, cmd)
        .map_err(|e| format!("Failed to write command {}: {e}", path.display()))
}

/// Reads the live daemon status if available and fresh (heartbeat < 10s).
pub fn read_daemon_status() -> Option<DaemonStatus> {
    let path = default_status_path();
    let text = std::fs::read_to_string(&path).ok()?;
    let mut status: DaemonStatus = serde_json::from_str(&text).ok()?;
    if let Ok(ts) = DateTime::parse_from_rfc3339(&status.updated_at) {
        let age = Utc::now().signed_duration_since(ts.with_timezone(&Utc));
        if age.num_seconds() > 8 {
            status.running = false;
            status.state = "stopped".to_string();
        }
    }
    Some(status)
}
