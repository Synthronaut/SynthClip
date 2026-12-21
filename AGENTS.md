# SynthClip Agent Guide

## Architecture
- `crates/synthclip-common`: Shared TOML config (`D:\SynthClip\config.toml`), status heartbeat (`D:\SynthClip\status.json`), command mailbox (`D:\SynthClip\cmd\`), and JSON sidecar schemas.
- `crates/synthclip-daemon`: Silent headless Windows tray daemon (`windows_subsystem = "windows"`). Zero-copy DXGI Desktop Duplication → D3D11 VideoProcessor (NV12) → NVENC (`Look-ahead` and `PVT/AQ` hard-disabled, `P1–P4`). 1 Hz NVML telemetry sidecar.
- `crates/synthclip-cli` (`synthclip.exe`): AI-native CLI bridge for inspecting, trimming, generating contact sheets, and uploading clips to Fireshare (`https://synthclip.158-101-88-35.sslip.io`).
- `ui/`: Tauri v2 + React + TypeScript dark-mode desktop UI (exits completely when closed).

## AI-Native CLI Examples
```powershell
.\target\release\synthclip.exe list --recent 10 --json
.\target\release\synthclip.exe inspect <clip_id> --json
.\target\release\synthclip.exe frames <clip_id> --interval 5
.\target\release\synthclip.exe edit <clip_id> --trim 00:10-00:40 --music track.mp3
.\target\release\synthclip.exe publish D:\SynthClip\clips\<clip_id>\<clip_id>.mp4
.\target\release\synthclip.exe daemon status
.\target\release\synthclip.exe daemon save
```

## Hard Rules
1. Never introduce CPU frame copies or live DirectX overlays into `synthclip-daemon`.
2. Keep `Look-ahead` and `Psycho Visual Tuning` (`enableAQ`, `enableTemporalAQ`) hard-disabled in `nvenc.rs`.
3. Never modify other projects on Oracle server `158.101.88.35`.
