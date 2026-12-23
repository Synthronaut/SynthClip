#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod capture;
mod chimes;
mod hotkeys;
mod nvenc;
mod nvenc_ffi;
mod ring_buffer;
mod telemetry;
mod tray;

use anyhow::Result;
use capture::DxgiCapture;
use chrono::Utc;
use clap::{Parser, ValueEnum};
use hotkeys::HotkeyEvent;
use nvenc::NvencEncoder;
use ring_buffer::RingBuffer;
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use synthclip_common::{
    default_cmd_dir, default_config_path, default_logs_dir, default_status_path, Codec,
    DaemonStatus, NvencPreset, SynthClipConfig,
};
use telemetry::TelemetryCollector;
use tracing::{error, info, warn};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId,
};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliCodec {
    H264,
    Hevc,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliPreset {
    P1,
    P2,
    P3,
    P4,
}

#[derive(Debug, Parser)]
#[command(
    name = "synthclip-daemon",
    about = "Ultra-light silent zero-copy D3D11 -> NVENC gameplay capture daemon"
)]
struct Cli {
    #[arg(long)]
    config: Option<PathBuf>,
    #[arg(long)]
    dump_default_config: bool,
    #[arg(long, value_enum)]
    codec: Option<CliCodec>,
    #[arg(long, value_enum)]
    preset: Option<CliPreset>,
    #[arg(long)]
    width: Option<u32>,
    #[arg(long)]
    height: Option<u32>,
    #[arg(long)]
    fps: Option<u32>,
    #[arg(long)]
    bitrate_kbps: Option<u32>,
    #[arg(long)]
    segment_seconds: Option<u32>,
    #[arg(long)]
    replay_buffer_seconds: Option<u32>,
    #[arg(long)]
    monitor: Option<u32>,
    #[arg(long)]
    buffer_dir: Option<PathBuf>,
    #[arg(long)]
    clips_dir: Option<PathBuf>,
    #[arg(long)]
    duration_secs: Option<u64>,
    #[arg(long)]
    save_on_exit: bool,
    #[arg(long)]
    no_chimes: bool,
    #[arg(long)]
    no_hotkeys: bool,
    #[arg(long)]
    no_tray: bool,
}

fn process_working_set_mb() -> f64 {
    unsafe {
        let mut pmc = PROCESS_MEMORY_COUNTERS::default();
        pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        if GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb).is_ok() {
            pmc.WorkingSetSize as f64 / (1024.0 * 1024.0)
        } else {
            0.0
        }
    }
}

fn foreground_window_title() -> String {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 256];
        let len = GetWindowTextW(hwnd, &mut buf);
        if len > 0 {
            String::from_utf16_lossy(&buf[..len as usize])
        } else {
            String::new()
        }
    }
}

fn foreground_window_pid() -> Option<u32> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        (pid != 0).then_some(pid)
    }
}

fn process_id_by_exe(exe_name: &str) -> Option<u32> {
    process_ids_by_exe().remove(&exe_name.to_ascii_lowercase())
}

fn process_ids_by_exe() -> HashMap<String, u32> {
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return HashMap::new();
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = HashMap::new();
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|c| *c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let current = String::from_utf16_lossy(&entry.szExeFile[..len]);
                found
                    .entry(current.to_ascii_lowercase())
                    .or_insert(entry.th32ProcessID);
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = windows::Win32::Foundation::CloseHandle(snapshot);
        found
    }
}

fn configured_game(config: &SynthClipConfig) -> Option<(u32, String, bool)> {
    let foreground_title = foreground_window_title().to_lowercase();
    let foreground_pid = foreground_window_pid();
    let processes = process_ids_by_exe();
    config
        .games
        .iter()
        .filter(|game| game.record_enabled)
        .find_map(|game| {
            let found_pid = if game.exe_name.trim().is_empty() {
                None
            } else {
                processes.get(&game.exe_name.to_ascii_lowercase()).copied()
            };
            let title_matches = !game.name.trim().is_empty()
                && foreground_title.contains(&game.name.to_lowercase());
            let pid = found_pid.or_else(|| title_matches.then_some(foreground_pid).flatten())?;
            let focused = foreground_pid == Some(pid) || title_matches;
            Some((pid, game.name.clone(), focused))
        })
}

fn poll_cmd_mailbox() -> Vec<String> {
    let dir = default_cmd_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("cmd"))
        .collect();
    paths.sort();

    let mut cmds = Vec::new();
    for p in paths {
        if let Ok(text) = fs::read_to_string(&p) {
            let trimmed = text.trim().to_string();
            if !trimmed.is_empty() {
                cmds.push(trimmed);
            }
        }
        let _ = fs::remove_file(&p);
    }
    cmds
}

fn write_status(status: &DaemonStatus) {
    let path = default_status_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(status) {
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, &json).is_ok() {
            let _ = fs::rename(&tmp, &path);
        }
    }
}

fn init_logging() {
    let log_dir = default_logs_dir();
    let _ = fs::create_dir_all(&log_dir);
    let log_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_dir.join("daemon.log"));

    if let Ok(file) = log_file {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
            )
            .with_target(false)
            .with_ansi(false)
            .with_writer(Arc::new(file))
            .try_init();
    } else {
        let _ = tracing_subscriber::fmt().with_target(false).try_init();
    }
}

fn write_failed_status(error_message: String) {
    write_status(&DaemonStatus {
        running: false,
        state: "error".to_string(),
        updated_at: Utc::now().to_rfc3339(),
        last_error: Some(error_message),
        ..Default::default()
    });
}

fn main() {
    init_logging();
    std::panic::set_hook(Box::new(|panic| {
        let error_message = panic.to_string();
        error!("Fatal daemon panic: {error_message}");
        write_failed_status(error_message);
    }));
    if let Err(error) = run_daemon() {
        let error_message = format!("{error:#}");
        error!("Daemon exited with an error: {error_message}");
        write_failed_status(error_message);
    }
}

fn run_daemon() -> Result<()> {
    let cli = Cli::parse();

    if cli.dump_default_config {
        let text = SynthClipConfig::default()
            .to_toml_pretty()
            .map_err(anyhow::Error::msg)?;
        print!("{text}");
        return Ok(());
    }

    let cfg_path = cli.config.unwrap_or_else(default_config_path);
    let mut cfg = SynthClipConfig::load_or_default(Some(&cfg_path)).unwrap_or_default();
    if !cfg_path.exists() {
        let _ = cfg.save_to(&cfg_path);
    }

    if let Some(c) = cli.codec {
        cfg.codec = match c {
            CliCodec::H264 => Codec::H264,
            CliCodec::Hevc => Codec::Hevc,
        };
    }
    if let Some(p) = cli.preset {
        cfg.preset = match p {
            CliPreset::P1 => NvencPreset::P1,
            CliPreset::P2 => NvencPreset::P2,
            CliPreset::P3 => NvencPreset::P3,
            CliPreset::P4 => NvencPreset::P4,
        };
    }
    if let Some(w) = cli.width {
        cfg.width = w;
    }
    if let Some(h) = cli.height {
        cfg.height = h;
    }
    if let Some(f) = cli.fps {
        cfg.fps = f.max(1);
    }
    if let Some(b) = cli.bitrate_kbps {
        cfg.bitrate_kbps = b;
    }
    if let Some(s) = cli.segment_seconds {
        cfg.segment_seconds = s.max(1);
    }
    cfg.replay_buffer_seconds = cfg
        .replay_buffer_seconds
        .clamp(cfg.segment_seconds, 3600.max(cfg.segment_seconds));
    if let Some(r) = cli.replay_buffer_seconds {
        cfg.replay_buffer_seconds = r.clamp(cfg.segment_seconds, 3600.max(cfg.segment_seconds));
    }
    if let Some(m) = cli.monitor {
        cfg.monitor_index = m;
    }
    if let Some(bd) = cli.buffer_dir {
        cfg.buffer_dir = bd;
    }
    if let Some(cd) = cli.clips_dir {
        cfg.clips_dir = cd;
    }
    if cli.no_chimes {
        cfg.chimes_enabled = false;
    }

    let _ = fs::create_dir_all(default_cmd_dir());

    info!("=== SynthClip Daemon started (silent tray + zero-copy NVENC) ===");

    let running = Arc::new(AtomicBool::new(true));
    {
        let r = running.clone();
        let _ = ctrlc::set_handler(move || {
            r.store(false, Ordering::SeqCst);
        });
    }

    let (hotkey_tx, hotkey_rx) = mpsc::channel::<HotkeyEvent>();
    let _hotkey_handle = if !cli.no_hotkeys {
        Some(hotkeys::spawn_hotkey_thread(hotkey_tx.clone()))
    } else {
        None
    };
    let _tray_handle = if !cli.no_tray {
        Some(tray::spawn_tray_thread(hotkey_tx, cfg.clips_dir.clone()))
    } else {
        None
    };

    let mut capture = DxgiCapture::new(cfg.monitor_index, cfg.width, cfg.height, cfg.fps)?;
    let mut encoder = NvencEncoder::new(
        &capture.device,
        capture.nv12_texture.clone(),
        capture.out_width,
        capture.out_height,
        cfg.fps,
        cfg.bitrate_kbps,
        cfg.segment_seconds,
        cfg.codec,
        cfg.preset,
    )?;
    let mut ring = RingBuffer::new(
        &cfg.buffer_dir,
        &cfg.clips_dir,
        cfg.codec,
        cfg.preset,
        capture.out_width,
        capture.out_height,
        cfg.fps,
        cfg.bitrate_kbps,
        cfg.segment_seconds,
        cfg.replay_buffer_seconds,
    )?;
    let mut telemetry = TelemetryCollector::new();
    let mic_muted_flag = Arc::new(AtomicBool::new(false));
    let mut game_state = configured_game(&cfg);
    let game_pid = Arc::new(AtomicU32::new(
        game_state.as_ref().map(|g| g.0).unwrap_or(0),
    ));
    let discord_pid = Arc::new(AtomicU32::new(
        process_id_by_exe("Discord.exe").unwrap_or(0),
    ));
    let mut audio_mgr = audio::AudioCaptureManager::start(
        cfg.replay_buffer_seconds,
        cfg.discord_buffer_minutes.saturating_mul(60),
        cfg.buffer_dir.join("audio_ring"),
        mic_muted_flag.clone(),
        game_pid.clone(),
        discord_pid.clone(),
    )?;

    chimes::play_start(cfg.chimes_enabled);

    let frame_interval = Duration::from_secs_f64(1.0 / cfg.fps as f64);
    let started_at = Instant::now();
    let mut next_frame_at = started_at;
    let mut last_status_at = started_at - Duration::from_secs(2);
    let mut last_telemetry_at = started_at;
    let mut stats_frames: u64 = 0;
    let mut stats_encode_us: u64 = 0;
    let mut stats_bytes: u64 = 0;
    let mut last_fps = cfg.fps as f64;
    let mut last_enc_ms = 0.0;
    let mut last_mbps = 0.0;
    let mut last_encode_latency_ms = 0.0f32;
    let mut last_sample = telemetry.sample(0.0, last_encode_latency_ms);
    let mut dropped_ticks: u64 = 0;
    let mut mic_muted = false;
    let mut manual_recording = false;
    let mut manual_game: Option<String> = None;
    let mut killed_by_hotkey = false;
    let mut last_saved_clip: Option<String> = None;
    let mut last_error: Option<String> = None;
    let mut last_tray_state = tray::TrayState::Recording;
    let mut first_capture_attempt_logged = false;
    let mut first_capture_frame_logged = false;
    let mut first_encode_logged = false;
    let mut last_game_active_at: Option<Instant> = None;
    let mut idle_buffer_cleared = false;

    let mut pending_events: Vec<HotkeyEvent> = Vec::new();

    while running.load(Ordering::Relaxed) {
        if let Some(limit_s) = cli.duration_secs {
            if started_at.elapsed() >= Duration::from_secs(limit_s) {
                info!("Reached --duration-secs={limit_s}; stopping cleanly");
                break;
            }
        }

        // Gather hotkey/tray events.
        while let Ok(ev) = hotkey_rx.try_recv() {
            pending_events.push(ev);
        }

        // Gather command mailbox commands from UI/CLI.
        for cmd in poll_cmd_mailbox() {
            match cmd.as_str() {
                "save" => pending_events.push(HotkeyEvent::SaveReplay),
                "bookmark" => pending_events.push(HotkeyEvent::Bookmark),
                "toggle_manual" => pending_events.push(HotkeyEvent::ToggleManual),
                "toggle_mic" => pending_events.push(HotkeyEvent::ToggleMic),
                "dump_discord" => pending_events.push(HotkeyEvent::DumpDiscord),
                "tag_issue" => pending_events.push(HotkeyEvent::TagIssue),
                "quit" => pending_events.push(HotkeyEvent::KillSwitch),
                "recover_orphans" => match ring.recover_orphans() {
                    Ok(Some(p)) => {
                        last_saved_clip = p.file_name().map(|s| s.to_string_lossy().to_string());
                        chimes::play_saved(cfg.chimes_enabled);
                    }
                    Ok(None) => {}
                    Err(e) => {
                        error!("Orphan recovery failed: {e}");
                        last_error = Some(e.to_string());
                    }
                },
                "discard_orphans" => {
                    ring.discard_orphans();
                    info!("Orphaned crash segments discarded");
                }
                "reload_config" => {
                    if let Ok(new_cfg) = SynthClipConfig::load_or_default(Some(&cfg_path)) {
                        cfg.privacy_shield_enabled = new_cfg.privacy_shield_enabled;
                        cfg.telemetry_enabled = new_cfg.telemetry_enabled;
                        cfg.chimes_enabled = new_cfg.chimes_enabled;
                        cfg.games = new_cfg.games;
                        cfg.crash_grace_seconds = new_cfg.crash_grace_seconds;
                        cfg.discord_buffer_minutes = new_cfg.discord_buffer_minutes.clamp(1, 60);
                        cfg.replay_buffer_seconds = new_cfg
                            .replay_buffer_seconds
                            .clamp(cfg.segment_seconds, 3600.max(cfg.segment_seconds));
                        ring.set_max_window_seconds(cfg.replay_buffer_seconds);
                        audio_mgr.resize_buffers(
                            cfg.replay_buffer_seconds,
                            cfg.discord_buffer_minutes.saturating_mul(60),
                        );
                        info!(
                            "Config reloaded (privacy_shield={}, telemetry={})",
                            cfg.privacy_shield_enabled, cfg.telemetry_enabled
                        );
                    }
                }
                _ => {}
            }
        }

        for ev in pending_events.drain(..) {
            match ev {
                HotkeyEvent::SaveReplay => {
                    let game = game_state.as_ref().map(|g| g.1.clone());
                    match ring.save_replay(game, Some(&audio_mgr)) {
                        Ok(path) => {
                            last_saved_clip =
                                path.file_name().map(|s| s.to_string_lossy().to_string());
                            last_error = None;
                            chimes::play_saved(cfg.chimes_enabled);
                        }
                        Err(e) => {
                            error!("Save replay failed: {e}");
                            last_error = Some(e.to_string());
                            chimes::play_error(cfg.chimes_enabled);
                        }
                    }
                }
                HotkeyEvent::Bookmark => {
                    ring.drop_bookmark("User bookmark (Alt+Num2)");
                    info!("Bookmark dropped");
                    chimes::play_bookmark(cfg.chimes_enabled);
                }
                HotkeyEvent::ToggleManual => {
                    if manual_recording {
                        let (session_audio, audio_error) = match audio_mgr.finish_manual_session() {
                            Ok(paths) => (paths, None),
                            Err(e) => {
                                error!("Could not finalize full-session audio: {e}");
                                (None, Some(e.to_string()))
                            }
                        };
                        match ring.finish_manual_recording(
                            manual_game.take(),
                            Some(&audio_mgr),
                            session_audio.as_ref(),
                        ) {
                            Ok(path) => {
                                last_saved_clip = path
                                    .file_name()
                                    .map(|name| name.to_string_lossy().to_string());
                                last_error = audio_error;
                                if let Some(paths) = session_audio {
                                    let _ = fs::remove_dir_all(paths.directory);
                                }
                                if last_error.is_some() {
                                    chimes::play_error(cfg.chimes_enabled);
                                } else {
                                    chimes::play_saved(cfg.chimes_enabled);
                                }
                            }
                            Err(e) => {
                                error!("Full-session recording save failed: {e}");
                                last_error = Some(e.to_string());
                                chimes::play_error(cfg.chimes_enabled);
                            }
                        }
                        manual_recording = false;
                    } else {
                        let stamp = Utc::now().format("%Y%m%d_%H%M%S");
                        let directory = cfg.buffer_dir.join(format!("manual_session_{stamp}"));
                        match audio_mgr.start_manual_session(directory) {
                            Ok(()) => match ring.start_manual_recording() {
                                Ok(()) => {
                                    manual_game = game_state.as_ref().map(|g| g.1.clone());
                                    manual_recording = true;
                                    info!("Full-session recording started");
                                    chimes::play_mic_toggle(cfg.chimes_enabled);
                                }
                                Err(e) => {
                                    let _ = audio_mgr.finish_manual_session();
                                    last_error = Some(e.to_string());
                                }
                            },
                            Err(e) => {
                                last_error = Some(e.to_string());
                                error!("Could not start full-session audio: {e}");
                            }
                        }
                    }
                }
                HotkeyEvent::ToggleMic => {
                    mic_muted = !mic_muted;
                    mic_muted_flag.store(mic_muted, Ordering::SeqCst);
                    info!("Mic track muted: {mic_muted}");
                    chimes::play_mic_toggle(cfg.chimes_enabled);
                }
                HotkeyEvent::DumpDiscord => {
                    let stamp = Utc::now().format("%Y%m%d_%H%M%S");
                    let out_dir = cfg.clips_dir.join(format!("voice_{stamp}"));
                    let _ = fs::create_dir_all(&out_dir);
                    let d_wav = out_dir.join("_discord.wav");
                    let m_wav = out_dir.join("_mic.wav");
                    let (hd, hm) = audio_mgr.dump_voice_tracks(
                        &d_wav,
                        &m_wav,
                        (cfg.discord_buffer_minutes * 60) as f64,
                    );
                    if hd || hm {
                        if let Some(ffmpeg) = synthclip_common::find_ffmpeg() {
                            let mp3 = out_dir.join(format!("voice_{stamp}.mp3"));
                            let mut cmd = std::process::Command::new(ffmpeg);
                            cmd.args(["-y", "-loglevel", "error"]);
                            let mut inputs = 0usize;
                            if hd {
                                cmd.arg("-i").arg(&d_wav);
                                inputs += 1;
                            }
                            if hm {
                                cmd.arg("-i").arg(&m_wav);
                                inputs += 1;
                            }
                            if inputs > 1 {
                                let labels = (0..inputs)
                                    .map(|i| format!("[{i}:a:0]"))
                                    .collect::<String>();
                                cmd.args([
                                    "-filter_complex",
                                    &format!("{labels}amix=inputs={inputs}:duration=longest"),
                                    "-b:a",
                                    "128k",
                                ]);
                            } else {
                                cmd.args(["-b:a", "128k"]);
                            }
                            let result = cmd.arg(&mp3).status();
                            let _ = fs::remove_file(&d_wav);
                            let _ = fs::remove_file(&m_wav);
                            if matches!(result, Ok(status) if status.success()) && mp3.exists() {
                                last_saved_clip = Some(format!("voice_{stamp}.mp3"));
                                info!("Saved Discord/voice buffer -> {}", mp3.display());
                                chimes::play_saved(cfg.chimes_enabled);
                            } else {
                                last_error = Some(
                                    "FFmpeg failed to create the Discord voice export".to_string(),
                                );
                                chimes::play_error(cfg.chimes_enabled);
                            }
                        } else {
                            last_error = Some(
                                "ffmpeg.exe not found; cannot export the Discord voice buffer"
                                    .to_string(),
                            );
                            chimes::play_error(cfg.chimes_enabled);
                        }
                    } else {
                        warn!("No audio buffered yet for Discord dump");
                        chimes::play_error(cfg.chimes_enabled);
                    }
                }
                HotkeyEvent::TagIssue => {
                    ring.tag_hardware_issue("User-tagged stutter / hardware issue (Alt+Num6)");
                    info!("Hardware issue tagged");
                    chimes::play_tag(cfg.chimes_enabled);
                }
                HotkeyEvent::KillSwitch => {
                    warn!("Kill Switch triggered — tearing down capture & freeing 100% GPU");
                    killed_by_hotkey = true;
                    running.store(false, Ordering::SeqCst);
                    break;
                }
            }
        }
        if !running.load(Ordering::Relaxed) {
            break;
        }

        // Frame pacing (zero busy spin).
        let now = Instant::now();
        if now < next_frame_at {
            let sleep_for = next_frame_at - now;
            if sleep_for > Duration::from_millis(2) {
                std::thread::sleep(sleep_for - Duration::from_millis(1));
            }
            while Instant::now() < next_frame_at {
                std::hint::spin_loop();
            }
        }
        next_frame_at += frame_interval;
        let after_wait = Instant::now();
        if after_wait > next_frame_at + frame_interval {
            let behind = ((after_wait - next_frame_at).as_secs_f64() * cfg.fps as f64) as u64;
            dropped_ticks += behind;
            next_frame_at = after_wait + frame_interval;
        }

        // Alt-Tab Privacy Shield: hold last frame cleanly when toggled on and focused on a browser/desktop.
        let fg_title = foreground_window_title();
        let game_active = game_state.is_some();
        let game_focused = game_state.as_ref().is_some_and(|g| g.2);
        let capture_allowed = game_active || manual_recording;
        let privacy_paused =
            cfg.privacy_shield_enabled && game_active && !game_focused && !manual_recording;

        if capture_allowed {
            last_game_active_at = Some(Instant::now());
            idle_buffer_cleared = false;
        } else if let Some(last_active) = last_game_active_at {
            if !idle_buffer_cleared
                && last_active.elapsed() >= Duration::from_secs(cfg.crash_grace_seconds as u64)
            {
                ring.clear_replay_buffer();
                idle_buffer_cleared = true;
            }
        }

        if capture_allowed && !privacy_paused {
            if !first_capture_attempt_logged {
                info!("First DXGI capture attempt started");
                first_capture_attempt_logged = true;
            }
            let ready = match capture.capture_to_nv12(0) {
                Ok(r) => r,
                Err(e) => {
                    error!("Capture error: {e}");
                    last_error = Some(e.to_string());
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
            };
            if !ready {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            if !first_capture_frame_logged {
                info!("First DXGI frame is ready in the NV12 texture");
                first_capture_frame_logged = true;
            }
        }

        let force_idr = ring.needs_new_segment();
        let enc_t0 = Instant::now();
        if capture_allowed && !privacy_paused {
            match encoder.encode_frame(force_idr) {
                Ok(pkt) => {
                    if !first_encode_logged {
                        info!("First NVENC packet returned ({} bytes)", pkt.bytes.len());
                        first_encode_logged = true;
                    }
                    let enc_us = enc_t0.elapsed().as_micros() as u64;
                    last_encode_latency_ms = (enc_us as f32) / 1000.0;
                    if let Err(e) = ring.write_packet(&pkt.bytes, pkt.is_idr) {
                        error!("Ring buffer write error: {e}");
                    }
                    stats_frames += 1;
                    stats_encode_us += enc_us;
                    stats_bytes += pkt.bytes.len() as u64;
                }
                Err(e) => {
                    error!("NVENC encode error: {e}");
                    last_error = Some(e.to_string());
                }
            }
        }

        // 1 Hz hardware telemetry sidecar sampling (NVML + RAM + CPU).
        if cfg.telemetry_enabled
            && capture_allowed
            && !privacy_paused
            && last_telemetry_at.elapsed() >= Duration::from_secs(1)
        {
            last_sample =
                telemetry.sample(started_at.elapsed().as_secs_f64(), last_encode_latency_ms);
            ring.push_telemetry(last_sample.clone());
            last_telemetry_at = Instant::now();
        }

        // Write live heartbeat status JSON once per second for the UI.
        if last_status_at.elapsed() >= Duration::from_secs(1) {
            game_state = configured_game(&cfg);
            game_pid.store(
                game_state.as_ref().map(|g| g.0).unwrap_or(0),
                Ordering::Relaxed,
            );
            discord_pid.store(
                process_id_by_exe("Discord.exe").unwrap_or(0),
                Ordering::Relaxed,
            );
            let elapsed_s = last_status_at.elapsed().as_secs_f64().max(0.001);
            if stats_frames > 0 {
                last_fps = stats_frames as f64 / elapsed_s;
                last_enc_ms = (stats_encode_us as f64 / stats_frames as f64) / 1000.0;
                last_mbps = (stats_bytes as f64 * 8.0) / (elapsed_s * 1_000_000.0);
                stats_frames = 0;
                stats_encode_us = 0;
                stats_bytes = 0;
            }
            let status = DaemonStatus {
                running: true,
                pid: std::process::id(),
                updated_at: Utc::now().to_rfc3339(),
                state: if privacy_paused {
                    "privacy_paused".to_string()
                } else if manual_recording {
                    "manual".to_string()
                } else if game_active {
                    "recording".to_string()
                } else {
                    "idle".to_string()
                },
                fps: if capture_allowed && !privacy_paused {
                    (last_fps * 10.0).round() / 10.0
                } else {
                    0.0
                },
                encode_ms: if capture_allowed && !privacy_paused {
                    (last_enc_ms * 100.0).round() / 100.0
                } else {
                    0.0
                },
                bitrate_mbps: if capture_allowed && !privacy_paused {
                    (last_mbps * 100.0).round() / 100.0
                } else {
                    0.0
                },
                ram_mb: (process_working_set_mb() * 10.0).round() / 10.0,
                vram_used_mb: last_sample.vram_used_mb,
                vram_total_mb: last_sample.vram_total_mb,
                gpu_util_pct: last_sample.gpu_util_pct,
                gpu_temp_c: last_sample.gpu_temp_c,
                cpu_pct: last_sample.cpu_pct,
                active_segments: ring.active_segment_count(),
                buffer_seconds: (ring.buffer_seconds() * 10.0).round() / 10.0,
                dropped_ticks,
                mic_muted,
                manual_recording,
                privacy_shield_active: privacy_paused,
                pending_bookmarks: ring.pending_bookmark_count(),
                pending_hardware_tags: ring.pending_tag_count(),
                orphaned_segments: ring.orphaned_count,
                last_saved_clip: last_saved_clip.clone(),
                last_error: last_error.clone(),
                active_window_title: game_state.as_ref().map(|g| g.1.clone()).unwrap_or(fg_title),
                codec: cfg.codec.as_str().to_uppercase(),
                preset: cfg.preset.as_str().to_uppercase(),
                resolution: format!("{}x{}@{}", capture.out_width, capture.out_height, cfg.fps),
            };
            write_status(&status);
            let desired_tray = if privacy_paused {
                tray::TrayState::Paused
            } else if mic_muted {
                tray::TrayState::Muted
            } else {
                tray::TrayState::Recording
            };
            if desired_tray != last_tray_state {
                tray::set_tray_state(desired_tray);
                last_tray_state = desired_tray;
            }
            last_status_at = Instant::now();
        }
    }

    if cli.save_on_exit && !killed_by_hotkey {
        let _ = ring.save_replay(None, Some(&audio_mgr));
    }

    audio_mgr.stop();
    drop(encoder);
    drop(capture);

    // Normal shutdown ends the rolling capture window. Remove its finalized
    // segments so the next launch does not mistake a clean stop for a crash.
    ring.cleanup_active();

    if killed_by_hotkey {
        chimes::play_kill(cfg.chimes_enabled);
    }

    write_status(&DaemonStatus {
        running: false,
        state: "stopped".to_string(),
        updated_at: Utc::now().to_rfc3339(),
        ..Default::default()
    });

    info!("Daemon stopped cleanly");
    Ok(())
}
