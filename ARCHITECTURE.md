# Project: SynthClip — Ultra-Light PC Gameplay Recorder & AI-Native Clip Pipeline

## 1. Core Design Philosophy & Hardware Constraints
- **Primary Target Rig:** Windows 11, Intel i9-11900F, NVIDIA RTX 3080 (10GB VRAM), 32GB DDR4, Dual NVMe SSDs.
- **Top Priority:** Absolute minimum FPS loss (<1–2%) and minimal VRAM footprint (critical for 10GB VRAM ceiling in *Star Citizen* / *Escape from Tarkov*).
- **Strict Separation:** The background capture daemon runs headless (~15–30 MB RAM, zero UI). The dark-mode desktop UI only runs when explicitly opened and terminates completely when closed.
- **AI-Friendly, Local First:** Local agents use the `synthclip` CLI with JSON output and direct edit/publish commands. No separate MCP service is required.

---

## 2. System Architecture (4 Decoupled Modules)

```text
[1. synthclip-daemon (Rust)]  --->  Writes segmented chunks + JSON/telemetry sidecars to NVMe #2
        ^                                      |
        | (IPC / Config)                       v
[2. synthclip-ui (Tauri v2)]  --->  Reads library, game cards, telemetry graphs (Closed during gaming)
                                               |
[3. synthclip-cli]            --->  FFmpeg trim/mix + Upload (Called by UI or AI agents)
                                               |
                                               v
[4. Oracle Ampere Server]     --->  Docker: shaneisrael/fireshare:latest-lite (ARM64) -> Discord Embeds
```

### Module 1: `synthclip-daemon` (Rust — Headless Background Service)
- **Video Capture:** Zero-copy **Windows Graphics Capture (WGC)** or **DXGI Desktop Duplication** (`windows-capture` v2.0+ or raw `windows` crate). Pass `ID3D11Texture2D` directly to **NVENC** without GPU-to-CPU memory copies.
- **NVENC Hard Rules:**
  - Codec: H.264 (AVC) or HEVC (configurable).
  - **Hard-disable** `Look-ahead` and `Psycho Visual Tuning` (prevents CUDA core contention).
  - Use dedicated NVENC silicon only (`P1–P4` fast presets).
- **Audio Capture (Zero Virtual Cables):**
  - Native Windows **WASAPI Process Loopback** (`AUDIOCLNT_ACTIVATION_TYPE_PROCESS_LOOPBACK`).
  - Auto-detects active audio processes and writes **independent audio tracks** into a single `.mkv` / fragmented `.mp4` container (Game, Discord, and Mic each have their own editable audio track).
  - Because capture is process-scoped, the daemon's own hotkey audio chimes are **never** recorded.
- **Gameplay Audio Tracks:**
  - Game, optional Discord comms, and microphone are independent editable tracks recorded only while a game is enabled or a manual session is explicitly active.
  - Each track follows the configured gameplay replay window and is stored as rotating 32 kbps Opus chunks; exported clips decode to standard audio tracks.
- **Crash & Reboot Persistence (Segmented Disk Ring Buffer):**
  - Store rolling replay buffer on **NVMe #2** (separate from the game installation drive) as 5–10 second fragmented chunks.
  - On game close or crash: **freeze the ring buffer** for a configurable grace period (default: 5 minutes) so the user can still trigger Save.
  - On full PC reboot: scan temp buffer directory on startup; if orphaned chunks exist, flag for user recovery (*Save* or *Discard*).
- **Alt-Tab Privacy Shield:**
  - Toggleable per-profile or global setting: pauses video capture (or holds last game frame) when the game window loses focus, with a manual override when desktop recording is desired.
- **Optional Synchronized Hardware and Game Telemetry Sidecar (`.jsonl`):**
  - **No live in-game HUD or DirectX hooks.**
  - When toggled on, polls once per second (1 Hz): GPU/VRAM/Temps via **NVML**, CPU/RAM via Windows counters, game frame intervals via the **PresentMon ETW collector**, and encoder latency.
  - Flushes line-by-line to `<clip_id>.telemetry.jsonl` alongside video chunks.
- **Global Hotkeys (`Alt + Numpad`) & Subtle Audio Chimes:**
  - `Alt + Num 1`: Save Replay (stitch the configurable 1–60 minute rolling replay buffer stored on NVMe #2).
  - `Alt + Num 2`: Drop Bookmark (append timestamp to `.meta.json`).
  - `Alt + Num 3`: Toggle Manual Continuous Recording; stopping finalizes the whole session as a saved clip.
  - `Alt + Num 4`: Mute/Unmute Mic Track (does not mute Discord).
  - `Alt + Num 6`: Tag Hardware Issue / Stutter (append timestamp to `.meta.json`).
  - `Alt + Num 0`: Emergency Kill Switch (immediately tear down capture pipeline & release 100% GPU/NVENC resources).

### Module 2: `synthclip-ui` (Tauri v2 + TypeScript/React — On-Demand Dark UI)
- **Lifecycle:** Launches only when opened by user; exits process completely on window close.
- **Theme:** Minimalist dark-mode UI, thin geometric sans-serif typography.
- **Game Cards:** Scans installed game directories, uses available local or public cover art, and displays cards with a single **Record / Ignore** toggle.
- **Simple Configuration:** Resolution & FPS sliders displaying plain-English performance trade-offs (e.g., *1080p 60fps: ~1–2% GPU, ~180MB VRAM*).
- **Capture Controls:** Replay Buffer length is set in minutes (1–60). Video and independent Game / Discord / microphone audio replay chunks are stored on NVMe #2. Settings estimates rolling and full-session disk use from the chosen bitrate and buffer length. The Capture dashboard has a one-click full-session record/save control; it starts the recorder if needed and shows the `Alt + Num 3` shortcut.
- **Game Collections & Post-Processing:**
  - Games is the primary clip browser; opening a game shows that game's recordings in its own collection. Unassociated work appears under **Other recordings**.
  - Clips receive a game-and-capture-time name by default and can be renamed in the collection. Do not use a generic “Last 30 seconds” label as the clip name.
  - The edit timeline has separate video, Game, Discord, microphone, and analytics lanes when those sources exist. Each lane has its own visibility control.
  - Independent audio track mute/volume controls and selected time-range replacement with silence, beep, or quack.
  - The source/look comparison divider appears only after a visual edit is applied and can be dragged over the preview.
  - **Post-Save Telemetry Auto-Tagger:** Parses `.telemetry.jsonl` on clip save/open to drop timeline markers for:
    - VRAM >= 9.5 GB
    - Frame-time spike > 50 ms
    - Abnormal game process exit (last 10s flagged as crash)
  - Toggleable telemetry overlay in the playback viewer + option to burn HUD onto exported `.mp4`.

### Module 3: `synthclip-cli` (AI-Native Interface)
- Every saved clip lives in a structured folder with `<id>.mkv`, `<id>.meta.json` (game name, track map, bookmarks, hardware tags), and optional `<id>.telemetry.jsonl`.
- Exposes clean CLI commands so local AI agents can inspect, edit, and publish clips:
  - `synthclip list --recent`
  - `synthclip inspect <id>` (returns tracks, bookmarks, telemetry spikes, and audio-volume peak timestamps for laughter/shouting detection)
  - `synthclip frames <id> --interval 5s` (generates low-res contact sheet for visual event lookup)
  - `synthclip edit <id> --trim 04:10-05:00 --mute discord --unmute discord:04:50-05:00 --music track.mp3 --burn-hud false`
  - `synthclip publish <file>` (uploads to Oracle Fireshare, copies Discord-ready embed URL to clipboard)
- `synthclip inspect <id> --json` reports telemetry and up to five spaced loud moments per audio track. `synthclip edit` accepts `--mute-track`, `--track-volume`, and `--censor` options so agents can edit named tracks and timed ranges.

### Module 4: Oracle Ampere (ARM64) Hosting — Fireshare
- **Host:** Existing Oracle Cloud Ampere (`aarch64`) server at `158.101.88.35` (shared with BTD, AXEN, Embers, RoomSplitter, RuneClash, SynthScan — **strict isolation required**; never modify other apps' files, Docker containers, ports, or Nginx configs).
- **Public URL:** `https://synthclip.158-101-88-35.sslip.io`
- **Reverse Proxy:** Host Nginx (`/etc/nginx/sites-available/synthclip-app`) terminating TLS via Let's Encrypt Certbot and proxying to `127.0.0.1:5020`.
- **Server Directory:** `/home/ubuntu/synthclip/`
- **Docker Image:** `shaneisrael/fireshare:latest-lite` (native `linux/arm64` support, uses system FFmpeg, no NVIDIA GPU required).
- **Capabilities:** Unique shareable URLs with native Discord inline video embeds, unique view counting, game-based sorting, and multi-user accounts for friends.
- **Transcoding:** Optional CPU transcoding (`ENABLE_TRANSCODING=true`, `TRANSCODE_GPU=false`) offloaded entirely to idle Oracle Ampere cores.

---

## 3. Recommended Directory Structure

```text
SynthClip/
├── ARCHITECTURE.md
├── PROGRESS.md
├── Cargo.toml                  # Rust workspace (Phase 2+)
├── crates/
│   ├── synthclip-common/       # Shared config, sidecar JSON schemas, IPC types
│   ├── synthclip-daemon/       # Headless recorder (WGC, NVENC, WASAPI, Telemetry, Hotkeys)
│   └── synthclip-cli/          # FFmpeg wrapper, telemetry auto-tagger, Fireshare uploader
├── ui/                         # Tauri v2 + React/Vite dark-mode frontend
└── deploy/
    ├── docker-compose.yml      # Oracle Ampere Fireshare Lite setup
    ├── .env.example            # Template for server-side /home/ubuntu/synthclip/.env
    └── nginx-synthclip.conf    # Host Nginx site template (synthclip.158-101-88-35.sslip.io)
```

---

## 4. Phased Build Plan (1 Phase = 1 Focused Agent Session)

### Phase 1: Oracle Fireshare Deployment
- Create `deploy/docker-compose.yml` using `shaneisrael/fireshare:latest-lite`.
- Configure host Nginx reverse proxy (`synthclip.158-101-88-35.sslip.io` -> `127.0.0.1:5020`) + Certbot TLS, isolated from existing apps.
- Verify a test `.mp4` serves cleanly with Open Graph video meta tags for inline Discord embeds + view counter.
- **Exit Criteria:** Dropping a link from your Oracle server into Discord plays inline.

### Phase 2: Headless Capture Prototype & Benchmark (Critical Gate)
- Build `synthclip-daemon` MVP: WGC/DXGI capture -> NVENC (Look-ahead/PVT off) -> 5s segmented disk ring buffer on NVMe #2.
- Implement `Alt + Num 1` (Save) and `Alt + Num 0` (Kill Switch) with subtle chimes.
- **Exit Criteria:** Benchmark inside *Star Citizen*; confirm <2% FPS loss and stable 10GB VRAM usage before writing UI code.

### Phase 3: Multi-Track Gameplay Audio & Crash Recovery
- Add WASAPI Process Loopback for independent Game / Discord / Mic tracks.
- Add crash freeze grace period (5 min) + reboot orphan chunk recovery.
- Capture Discord comms only as an optional independent audio track during gameplay or manual recording; apply the Alt-Tab Privacy Shield to audio capture too.

### Phase 4: Telemetry Sidecar & Auto-Tagger
- Add optional 1 Hz NVML + ETW telemetry logger to `.telemetry.jsonl`.
- Add `Alt + Num 2` (Bookmark) and `Alt + Num 6` (Hardware Tag).
- Build post-save parser in `synthclip-cli` to flag VRAM >= 9.5 GB, >50ms frame spikes, and crashes.

### Phase 5: `synthclip-cli` (AI Bridge) & Uploader
- Implement FFmpeg trim, per-track mute/unmute ranges, background music mix, audio-spike detection, and Fireshare upload + clipboard copy.
- Add `AGENTS.md` / `README.md` with exact CLI examples so Antigravity/Codex can drive it effortlessly.

### Phase 6: Minimal Dark-Mode UI (`synthclip-ui`)
- Build Tauri v2 frontend: game cards, clip library with multi-track playback, and toggleable telemetry graph.
- Verify UI process exits cleanly on close while `synthclip-daemon` remains in the system tray.

---

## 5. Agent Handoff Rules (For Antigravity / Codex)
1. **Read only what you need:** Work strictly within the active phase's crate/folder.
2. **Never break the zero-copy rule:** Do not introduce CPU frame copies or live DirectX overlays into `synthclip-daemon`.
3. **Update `PROGRESS.md`:** At the end of each session, log completed tasks, tested benchmarks, and the exact next file to touch so the next model can resume with zero ramp-up.
4. **Oracle server isolation:** Never modify files, containers, ports, or Nginx configs belonging to other projects on `158.101.88.35`.
