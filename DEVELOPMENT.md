# SynthClip Development

## Capture controls
- Set the rolling replay window in **Settings → Replay Buffer (minutes)**. The supported range is 1–60 minutes; video and independent Game / optional Discord comms / microphone Opus audio tracks are buffered on the configured NVMe drive while a game or manual session is recording. `Alt + Num 1` saves that recent window.
- Discord audio is captured only as an optional track alongside gameplay or an explicit manual recording. It has no standalone recording mode or longer voice buffer.
- Game, Discord, and microphone audio are captured to Opus during replay and manual sessions. Final clip audio is AAC: 128 kbps for the game lane and 64 kbps for each optional Discord/microphone lane.
- The storage estimate below the recording controls recalculates from the selected video bitrate and replay window. It shows rolling video, three 32 kbps audio tracks, the combined buffer, and full-session recording space per hour.
- In the Clip Editor, the export size estimate follows the selected trim and playback speed and scales from the source clip’s average size; it is labeled approximate because effects and audio edits alter the result.
- **Record Full Session** on the Capture dashboard starts capture and saves the entire session when pressed again. `Alt + Num 3` is the matching global hotkey. Game, Discord, and microphone audio are retained as separate tracks for the session.
- `synthclip inspect <id> --json` reports clip metadata, telemetry markers, and loud audio moments by track. Example edit controls: `--mute-track Discord`, `--track-volume Discord=0.5`, and `--censor 'Discord@00:10-00:12@beep'`.
- To enable real game frame timing, run `powershell -ExecutionPolicy Bypass -File .\scripts\install-presentmon.ps1` once. It installs the official PresentMon 2.6.1 x64 executable at `D:\SynthClip\tools\PresentMon-2.6.1-x64.exe` and checks its pinned SHA-256. PresentMon reads Windows ETW presentation events; if Windows denies ETW access, hardware telemetry still works and game frame time is omitted.
- The project repository is [SynthClip on GitHub](https://github.com/Synthronaut/SynthClip).

## Source repository

The canonical source repository is:

https://github.com/Synthronaut/SynthClip

The local project should use that repository as its `origin` remote. Do not push unrelated projects or server changes.

## Delivery rule

After each major feature completion:

1. Build the affected components, including the release Tauri executable when the desktop UI changes.
2. Launch and verify the exact built artifact that users run.
3. Run the relevant checks (`npm run build`, `cargo check`, and any focused tests).
4. Commit the verified change with a descriptive message.
5. Push the commit to `origin` on the active branch.

Never claim a UI feature is complete based only on source changes; the built application must be verified first.

## Current product priorities

- Games is the primary clip browser: captured clips are stored under `<clips_dir>\\<game>\\<clip_id>`, while unassociated material appears under Other recordings.
- Clips are named with game and capture date/time by default and can be renamed directly from the game collection.
- The editor timeline exposes video, audio, and analytics lanes with per-track visibility.
- Audio censor ranges support silence, beep, and quack replacements.
- Source/look comparison appears only after a visual edit is active; the divider must drag across the preview and remain hidden in Trim and on the untouched Original effect state.
- The source/look divider is a subtle dotted overlay. Clip playback has its own scrubber and playhead; moving the comparison divider never changes playback position.
- The editor preview uses the available content width; Trim, Effects, Text, and Audio controls sit below it. The editor has no Contact Sheet button.
- Audio censor ranges can be selected on an individual lane, moved, resized from either edge, replaced, and removed by context-click or Delete. Range creation uses the selected timeline interval, without duplicate add-range buttons.
- Games is the clip browser. Opening a game replaces the grid with that game's collection; do not append its clips below the game cards.
- New captures use independent Windows process-loopback lanes for Game and Discord when the target processes are available; legacy clips may retain a mixed audio lane and are labeled accordingly.
