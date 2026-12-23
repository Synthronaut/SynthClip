export type Codec = "h264" | "hevc";
export type NvencPreset = "p1" | "p2" | "p3" | "p4";

export interface GameProfile {
  id: string;
  name: string;
  exe_name: string;
  install_dir: string;
  record_enabled: boolean;
  override_width: number | null;
  override_height: number | null;
  override_fps: number | null;
  cover_url: string | null;
}

export interface SynthClipConfig {
  codec: Codec;
  preset: NvencPreset;
  width: number;
  height: number;
  fps: number;
  bitrate_kbps: number;
  segment_seconds: number;
  replay_buffer_seconds: number;
  monitor_index: number;
  buffer_dir: string;
  clips_dir: string;
  chimes_enabled: boolean;
  stats_interval_seconds: number;
  privacy_shield_enabled: boolean;
  telemetry_enabled: boolean;
  auto_low_light_filter: boolean;
  crash_grace_seconds: number;
  discord_buffer_minutes: number;
  fireshare_url: string;
  fireshare_username: string;
  steamgriddb_api_key: string;
  games: GameProfile[];
}

export interface DaemonStatus {
  running: boolean;
  pid: number;
  updated_at: string;
  state: string;
  fps: number;
  encode_ms: number;
  bitrate_mbps: number;
  ram_mb: number;
  vram_used_mb: number;
  vram_total_mb: number;
  gpu_util_pct: number;
  gpu_temp_c: number;
  cpu_pct: number;
  active_segments: number;
  buffer_seconds: number;
  dropped_ticks: number;
  mic_muted: boolean;
  manual_recording: boolean;
  privacy_shield_active: boolean;
  pending_bookmarks: number;
  pending_hardware_tags: number;
  orphaned_segments: number;
  last_saved_clip: string | null;
  last_error: string | null;
  active_window_title: string;
  codec: string;
  preset: string;
  resolution: string;
}

export interface AppOverview {
  status: DaemonStatus;
  config: SynthClipConfig;
  ffmpeg_available: boolean;
  config_path: string;
}

export interface ClipMarker {
  offset_seconds: number;
  kind: string;
  note: string;
}

export interface TrackMeta {
  index: number;
  label: string;
  source_process: string | null;
}

export interface ClipMeta {
  id: string;
  display_name?: string | null;
  folder?: string;
  game: string | null;
  created_at: string;
  codec: Codec;
  preset: NvencPreset;
  width: number;
  height: number;
  fps: number;
  bitrate_kbps: number;
  duration_seconds: number;
  total_frames: number;
  total_bytes: number;
  segment_count: number;
  video_file: string;
  tracks: TrackMeta[];
  bookmarks: ClipMarker[];
  hardware_tags: ClipMarker[];
  raw_annex_b: boolean;
  published_url: string | null;
  telemetry_file: string | null;
}

export interface ClipEntry {
  dir: string;
  video_path: string;
  meta: ClipMeta;
  auto_tags: ClipMarker[];
  peak_vram_mb: number;
  peak_gpu_temp_c: number;
  peak_encode_latency_ms: number;
}

export interface TelemetrySample {
  ts: string;
  offset_seconds: number;
  vram_used_mb: number;
  vram_total_mb: number;
  gpu_util_pct: number;
  gpu_temp_c: number;
  cpu_pct: number;
  ram_used_mb: number;
  encode_latency_ms: number;
}
