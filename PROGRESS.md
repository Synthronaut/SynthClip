# SynthClip Progress

See [FEATURE_AUDIT.md](FEATURE_AUDIT.md) for the current code-backed feature-completeness review and remaining product work.

## Phase 1: Oracle Fireshare Deployment — Complete & Verified

### What Was Built & Verified
- Renamed the project spec from GhostClip to **SynthClip** in [ARCHITECTURE.md](ARCHITECTURE.md).
- Created deployment files in `deploy/` ([docker-compose.yml](deploy/docker-compose.yml), [.env.example](deploy/.env.example), [nginx-synthclip.conf](deploy/nginx-synthclip.conf)) and [.gitignore](.gitignore).
- Live on `158.101.88.35` (`/home/ubuntu/synthclip/`, container `synthclip-fireshare` on `127.0.0.1:5020`, isolated Nginx site `/etc/nginx/sites-available/synthclip-app`, Let's Encrypt TLS expiring `2027-03-21`).
- Public URL: `https://synthclip.158-101-88-35.sslip.io` (HTTP/2 enabled, `301` redirect from HTTP, `healthy`).
- Post-cleanup server state (user audit): **`43G / 193G` used (`151G` free, 22%)**, test clip and orphaned leftovers cleaned up, all remaining live services healthy.

---

## Phase 2: Headless Capture Prototype & Benchmark — Complete (Awaiting *Star Citizen* Benchmark Gate)

### Toolchain Installed
- **Rust:** `rustup 1.29.3`, `rustc 1.100.1`, `cargo 1.100.1` (`x86_64-pc-windows-msvc`).
- **Existing PC tools reused:** VS 2019 Build Tools (`MSVC 14.29.30133`), Windows SDK `10.0.19041.0`, NVIDIA RTX 3080 (`621.47`, `nvEncodeAPI64.dll` API max `13.1`, targeting verified `12.1`).
- **Drives:** `C:\` (`Samsung SSD 970 EVO Plus 1TB`, ~227 GB free), `D:\` (secondary NVMe `Micron_2450`, ~88 GB free — default ring buffer location `D:\SynthClip\buffer`).

### What Was Built
- Workspace root [Cargo.toml](Cargo.toml) (release profile: `opt-level = 3`, `lto = "thin"`, `strip = "symbols"`).
- `crates/synthclip-common`:
  - [Cargo.toml](crates/synthclip-common/Cargo.toml) & [src/lib.rs](crates/synthclip-common/src/lib.rs) — `SynthClipConfig` (TOML), `Codec` (`H264` | `Hevc`), `NvencPreset` (`P1`–`P4`), `ClipMeta` (`.meta.json`), `TrackMeta`, `ClipMarker`, `SegmentMeta`.
- `crates/synthclip-daemon` (**release binary: `1.97 MB`**):
  - [src/nvenc_ffi.rs](crates/synthclip-daemon/src/nvenc_ffi.rs) — Byte-verified NVENC API 12.1 C-ABI structs & function-table offsets (verified via VS 2019 `cl.exe` against NVIDIA `nvEncodeAPI.h` n12.1.14.0, locked by unit test).
  - [src/nvenc.rs](crates/synthclip-daemon/src/nvenc.rs) — Direct `ID3D11Texture2D` (NV12, VRAM-resident) → NVENC zero-copy encoder. Hard-disables `enableLookahead`, `enableExtLookahead`, `lookaheadDepth = 0`, `enableAQ` (spatial PVT), `enableTemporalAQ`, and `aqStrength = 0`. Sets `LOW_LATENCY`, `frameIntervalP = 1` (no B-frames), `zeroReorderDelay = 1`, `repeatSPSPPS = 1`.
  - [src/capture.rs](crates/synthclip-daemon/src/capture.rs) — Zero-copy DXGI Desktop Duplication (`IDXGIOutputDuplication`) with automatic `DXGI_ERROR_ACCESS_LOST` recovery + fixed-function D3D11 `ID3D11VideoProcessor` for GPU-only BGRA→NV12 conversion and scaling (2560×1440 → 1920×1080 on video silicon, zero CPU pixel copies, zero staging textures).
  - [src/ring_buffer.rs](crates/synthclip-daemon/src/ring_buffer.rs) — 5-second self-contained Annex-B chunk ring buffer on `D:\SynthClip\buffer\active\` with rolling window pruning and `save_replay()` stitching into `D:\SynthClip\clips\<id>\` + `<id>.meta.json`.
  - [src/hotkeys.rs](crates/synthclip-daemon/src/hotkeys.rs) — Zero-polling Win32 `RegisterHotKey` thread (`Alt + Num 1` = Save Replay, `Alt + Num 0` = Emergency Kill Switch).
  - [src/chimes.rs](crates/synthclip-daemon/src/chimes.rs) — Subtle synthesized in-memory PCM WAV chimes via Win32 `PlaySoundW` (zero external files).
  - [src/main.rs](crates/synthclip-daemon/src/main.rs) — Headless daemon loop, CLI flags, RAM / encode-latency / dropped-tick telemetry logging, explicit GPU/NVENC teardown on exit or Kill Switch.
- App Icon & Desktop Launcher:
  - [scripts/generate_icon.py](scripts/generate_icon.py) — 4× supersampled icon generator.
  - [assets/synthclip-icon-1024.png](assets/synthclip-icon-1024.png), [assets/synthclip-icon.png](assets/synthclip-icon.png), [assets/synthclip.ico](assets/synthclip.ico) (multi-size: `16`–`256 px`, reusable for Phase 6 Tauri UI).
  - [scripts/launch-synthclip.bat](scripts/launch-synthclip.bat) & Desktop shortcut `C:\Users\Dev\Desktop\SynthClip.lnk`.

### Tested Smoke Benchmarks (RTX 3080, 2560×1440 Monitor → 1080p60 NV12, Preset P3)
- **Build & Unit Tests:** `cargo test --workspace` → **`1 passed, 0 failed`** (`nvenc_12_1_struct_sizes_match_c_header`); `cargo build --release --bin synthclip-daemon` → **0 warnings, 1.97 MB exe**.
- **H.264 12s Live Capture (`16 Mbps`, 3 × 5s chunks):**
  - `60.1 fps` | `enc = 2.55 ms/frame` | `dropped = 0` | `RAM = 45.8–50.6 MB` | `721 frames` (`6.81 MB` static desktop)
  - NAL verification: `3` SPS (`7`), `3` PPS (`8`), `3` IDR (`5`), `718` P-slices (`1`) → `721` exact frames; starts with SPS.
- **HEVC 8s Live Capture (`12 Mbps`, 2 × 5s chunks):**
  - `481 frames` (`3.11 MB` static desktop) | `dropped = 0` | `RAM = 45.7 MB`
  - **VRAM Delta (`nvidia-smi`):** Idle `1165 MiB` → Mid-encode **`1242 MiB` (~77 MiB overhead!)** → After exit `1195 MiB`.
  - NAL verification: `2` VPS (`32`), `2` SPS (`33`), `2` PPS (`34`), `2` IDR (`19`), `479` Trail-P (`1`) → `481` exact frames; `seg_000002.hevc` verified starting with VPS (`32`).
- Temporary smoke-test captures were cleaned from `D:\SynthClip\`.

### Manual Exit Criteria Check (*Star Citizen* Benchmark Gate)
Run in a terminal while playing *Star Citizen*, then check FPS impact and VRAM usage (`Alt + Num 1` saves a clip, `Alt + Num 0` triggers Emergency Kill Switch and releases 100% GPU/NVENC):
```powershell
.\target\release\synthclip-daemon.exe
```
*(Optional flags: `--codec hevc --preset p2 --bitrate-kbps 20000 --replay-buffer-seconds 120`)*
Confirm <2% FPS loss and stable 10 GB VRAM before starting Phase 6 UI work.

---

## Next Step: Phase 3–6 Build Complete (Ready for Live Desktop & *Star Citizen* Testing)
All core modules are now built and compiled in release mode:
- **`synthclip-daemon.exe`** (`target/release/synthclip-daemon.exe`): Silent headless Windows tray daemon (`windows_subsystem = "windows"`, zero console window!), custom system tray icon (`assets/synthclip.ico`), zero-copy DXGI → D3D11 VideoProcessor (NV12) → NVENC (`Look-ahead` and `PVT/AQ` hard-disabled, `P1–P4`), 5s segmented ring buffer on `D:\SynthClip\buffer`, crash-orphan preservation & recovery (`orphaned/`), automatic zero-reencode FFmpeg `.mp4` remux (`D:\SynthClip\tools\ffmpeg\bin\ffmpeg.exe`), 1 Hz NVML + RAM/CPU telemetry sidecar (`.telemetry.jsonl`), Alt-Tab Privacy Shield, file-based command mailbox (`D:\SynthClip\cmd\`), live `status.json` heartbeat, and gameplay hotkeys for replay, bookmarks, manual recording, mic mute, issue tags, and emergency stop.
- **`synthclip.exe`** (`target/release/synthclip.exe`): AI-native CLI bridge (`list`, `inspect` with VRAM ≥ 9.5 GB & > 50 ms frame-spike auto-tagging, `frames` contact sheet, `edit` trim/music mix, `publish` Fireshare upload, `daemon` controls). See [AGENTS.md](AGENTS.md).
- **`synthclip-ui.exe`** (`ui/src-tauri/target/release/synthclip-ui.exe`): Dark-mode Tauri v2 + React + TypeScript desktop UI with Capture Dashboard, live telemetry cards, orphaned-chunk recovery banner, game-first collections (opening a game replaces the grid with that game's clips), renameable game-and-time clip names, independent timeline lanes, and Settings. Exits cleanly when closed while the tray daemon stays lightweight if started. This supersedes the earlier “Clip Library / Last 30s” description.
- **Shortcuts:** Desktop (`C:\Users\Dev\Desktop\SynthClip.lnk`) and Start Menu (`%APPDATA%\Microsoft\Windows\Start Menu\Programs\SynthClip.lnk`) both launch `synthclip-ui.exe` with `assets/synthclip.ico`.

### Completed Polish Pass (Audio, Artwork, Auto-Scan & Telemetry Graph)
- **Native WASAPI Multi-Track Audio** ([audio.rs](crates/synthclip-daemon/src/audio.rs)):
  - Zero-virtual-cable desktop/Discord loopback (`eRender` + `AUDCLNT_STREAMFLAGS_LOOPBACK`) and independent microphone capture (`eCapture`) respecting live `Alt + Num 4` mic mute.
  - The initial implementation muxed Game and Discord together on Track 1; that did not meet the design requirement and is superseded by independent process-loopback tracks for Game and Discord, plus a separate microphone track when those sources are available. The demo clip has separate Game, Discord, and Microphone streams.
  - The old `Alt + Num 5` standalone voice export was removed. Discord is now an optional comms track inside gameplay and manual session clips.

- **Dynamic System Tray Icon** ([tray.rs](crates/synthclip-daemon/src/tray.rs)): swaps between coral (recording), amber (privacy shield paused), and slate (mic muted).
- **Automatic Game Detection & Real Artwork** (`ui/src-tauri/src/main.rs`, `ui/public/covers/`):
  - Auto-scans on app startup (no manual Scan button), parses Steam `appmanifest_*.acf` (fixing `Dota 2` and filtering overlays/redistributables), detects `Escape from Tarkov`, `Escape from Tarkov: Arena`, `Star Citizen`, and `RuneClash`.
  - Real artwork for all 8 detected games (Steam CDN, `arena.tarkov.com`, `cdn.robertsspaceindustries.com` local cached `star_citizen.jpg`, and RuneClash `Splitwater.png`).
- **In-App Clip Editor & Telemetry Graph** (`ui/src/App.tsx`):
  - **Edit** modal (Trim Start/End, optional music mix, contact sheet).
  - **Stats** modal (SVG sparklines for VRAM GB, GPU Temp °C, and Frame Time ms + auto-tagged spike badges).
  - Game cards simplified to artwork + **Game size on disk** + **Clips size on disk** + single auto-record toggle (removed redundant `Record` pill & remove button).
  - Direct on-disk orphan Discard/Recover works even when the daemon is stopped; live GPU VRAM/temp/util always populates on the dashboard.
- **Sample Clip for UI Testing:** `D:\SynthClip\clips\sample_star_citizen\` contains a 2-minute editor fixture with separate generated Game/Discord audio streams, a silent microphone stream, 2 bookmarks, and a synthetic 120s telemetry sidecar. It is not a real gameplay capture or performance benchmark.
- **Visual Clip Editor (`ui/src/ClipEditor.tsx`):**
  - Full-bleed live `<video>` playback inside WebView2 via Tauri `protocol-asset` (`convertFileSrc`), Spacebar play/pause, Left/Right seek, Skip ±5s, live preview of filters/fades/motion/aspect crop/animated text overlays.
  - Current layout places a full-width 16:9 preview and timeline above the editor tools. Preview playback has its own seek bar; the translucent dotted compare divider is only rendered for active visual edits. The editor Contact Sheet action and redundant per-track range-add buttons were removed. Censor blocks on the timeline can be selected, dragged, edge-resized, and deleted with right-click or Delete.
  - Interactive draggable timeline with In/Out trim handles, live playhead, clickable bookmark pins, and clickable VRAM/frame-spike markers.
  - Tabbed editor panel: **Trim** (speed `0.25×–2×`, aspect `16:9` / `9:16` / `1:1`, timestamp badge), **Effects** (Slow Zoom In/Out, Pulse, 6 color looks, Fade In/Out, Brightness/Contrast/Saturation), **Text** (Fade In/Out, Slide Up, Pop, Static animations, size/color/position/timing), **Audio** (mute/volume + native **Browse…** music file picker).
  - Backend FFmpeg renderer (`edit_clip_advanced`) verified live against `sample_star_citizen.mp4`.
- **Real-World Timestamps & Interactive Telemetry (`ui/src/TelemetryModal.tsx`):**
  - Every clip now displays its local date and real-world **start – end time** in the Clip Library, Clip Editor header, and Telemetry modal.
  - Replaced bare sparklines with labeled X/Y axes, min/max values, dashed warning thresholds (`9.5 GB` VRAM, `83°C` throttle, `50 ms` frame spike), synchronized hover crosshair + live readout, and **click-to-jump** directly into the Clip Editor at that exact second.
- **Per-Track Audio Mixer & Auto Low-Light Gamma Filter:**
  - Independent Track Mixer in **Clip Editor → Audio** for every track in `meta.tracks` (Volume `0–200%`, Mute toggle, selected timeline ranges with silence/beep/quack replacement, and editable range boundaries), backed by FFmpeg multi-stream `filter_complex` mixing (`count_audio_streams` + `enable='between(t,s,e)'`).
  - **Auto Low-Light Boost** (`analyze_clip_brightness` via FFmpeg `signalstats` `YAVG`) with reduced gentle starting values, lighter Night Boost and Ultra Dark presets, and a resettable live Gamma slider (`0.50–2.50`) with an SVG `<feComponentTransfer>` real-time preview. Source/look comparison is hidden until a visual edit is active and the preview divider is draggable.
  - Added global **Auto Low-Light Filter** toggle in **Settings**.

### Replay Audio Storage Correction
- Rolling audio uses rotating 32 kbps Opus chunks under `<buffer_dir>\audio_ring\{game,discord,microphone}` and follows the configured 1–60 minute gameplay replay window.
- Discord and microphone tracks are captured only while gameplay or an explicit manual session is active. There is no standalone voice recorder or independent Discord buffer.
- Saved clips export independent Game, optional Discord, and microphone tracks. Full-session audio streams directly to 32 kbps Opus files and is encoded to AAC during final MP4 muxing.
- The Settings estimate includes all three rolling Opus tracks; the editor export estimate follows trim duration and playback speed.

---

## Remediation Pass — Source Fixes and Build Verification

### Completed in this pass
- Per-game `Record / Ignore` now gates video capture. Full-session recording remains an explicit override. The optional privacy shield pauses the game capture when its process is no longer foreground, and `crash_grace_seconds` retains the replay buffer for the configured period after the game exits.
- Game process discovery now builds one process-name map per refresh instead of taking a process snapshot once per configured game. Changes to game profiles and voice/recovery settings reload in the running daemon.
- Discord comms and microphone are optional gameplay audio tracks. Their rings now follow the replay window and use 32 kbps Opus chunks, eliminating the standalone 60-minute voice buffer that could consume about 1.38 GB/hour as PCM.
- CLI clip discovery now walks the nested game/clip directory structure. CLI music edits now mix music with source audio, and Fireshare publish uses the documented upload-token route, derives the Fireshare video URL from its documented ID format, copies the URL to the Windows clipboard, and records it in clip metadata when available.
- Telemetry now calls the recorded metric **encoder latency**. The UI no longer presents encoder call duration as game frame time or auto-tags it as an in-game stutter. PresentMon ETW frame-time collection has since been added (see the latest pass below).
- The game browser no longer puts unassociated clips in every game collection. The global Auto Low-Light setting now runs the editor’s brightness analysis when a clip is opened.
- Encoder setting saves now tell the user when a recorder restart is required. Daemon discovery no longer depends on a hardcoded user checkout path.
- UI clip operations now restrict editing, telemetry reads, playback, and deletion to valid clip folders in the configured library. Permanent deletion requires confirmation; opening files and links no longer passes user-controlled strings through `cmd.exe`.

### Verification
- `cargo check --workspace` — passed.
- `cargo test --workspace` — passed (NVENC ABI layout and Opus ring compression/export tests).
- `cargo clippy --workspace --all-targets -- -D warnings` — passed.
- `cargo test --manifest-path ui/src-tauri/Cargo.toml` — passed (clip path boundary test).
- `cargo clippy --manifest-path ui/src-tauri/Cargo.toml --all-targets -- -D warnings` — passed.
- `npm run build` — passed.
- `npm run tauri build` — passed to an isolated target at `target/verify-ui/release/synthclip-ui.exe`. The normal release executable was already running and was left open.
- The UI and CLI were not used to upload a clip to Fireshare because no upload token is configured in the repository. Oracle public root was reachable with HTTP 200; this does not verify token upload or Discord playback.

### Remaining acceptance gates
- Run the gameplay performance benchmark in Star Citizen and Tarkov. The target FPS/VRAM criteria have not been measured in this pass.
- Confirm ETW game frame-time collection and audio-level peak timestamps on a supported host.
- Complete end-to-end Fireshare upload/share verification with a configured token.
- Steam game profiles without executable names still rely on foreground title matching. Process-path based identification and packaging the daemon beside a distributable UI installer remain unfinished.
- No Pira integration exists in this repository; the user confirmed they do not know what Pira is, so Oracle Fireshare remains the only server integration.
- The available `sample_star_citizen` metadata identifies its Game audio as generated ambience and its microphone lane as silent. It is an editor/demo fixture, not a real gameplay/audio validation clip; its synthetic VRAM timeline is also not benchmark evidence.

### Latest completion pass — audio footprint, AI editing, and diagnostics
- Manual-session Game, Discord, and microphone tracks stream directly to Opus instead of storing uncompressed PCM/WAV. Live audio is configured at 32 kbps per lane (about 14 MB/hour/lane); final AAC output is capped at 128 kbps for Game and 64 kbps for each optional lane (256 kbps combined / about 115 MB/hour).
- Added on-demand per-track audio peak timestamps to `inspect`, plus AI CLI controls for named-track mute/volume, trim, timed silence/beep/quack censoring, music mixing, and output selection. Censor ranges are translated from source clip timestamps into the trimmed output timeline.
- Added PresentMon ETW frame intervals to telemetry, a pinned-checksum installer script, distinct UI charting for frame time versus encoder latency, and >50 ms frame-time markers. ETW values remain unavailable when the Windows account cannot read presentation events.
- Added abnormal game-process exit markers and a telemetry burn-in path in the editor. Removed unused SteamGridDB credential and per-game encoder override fields.
- Updated `FEATURE_AUDIT.md` with source-complete features and the remaining distribution and host acceptance gates.
- Verification: `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `npm run build`, and isolated Tauri release build pass. The Rust CLI/daemon release build is being verified. ETW access, real game capture/load, Fireshare authenticated upload, and clean-machine packaging still need their respective host/environment checks.
