# SynthClip Feature Audit

This audit compares the product promises in `ARCHITECTURE.md` and `DEVELOPMENT.md` with the current Rust, TypeScript, and Tauri implementation. A source feature marked implemented still needs real capture testing where hardware, games, or server credentials are involved.

## Implemented product paths

| Area | Current state | Evidence / boundary |
| --- | --- | --- |
| Gameplay replay capture | Implemented in source | DXGI desktop capture, NV12 GPU processing, NVENC, segmented replay ring, save replay hotkey and UI control. Performance and real-game behavior remain unmeasured. |
| Manual session capture | Implemented in source | Start/stop control saves the session as a clip. Each active audio lane streams directly to 32 kbps Opus during capture instead of staging giant PCM/WAV files. Final MP4 audio is AAC at up to 128 kbps for game audio and 64 kbps each for Discord and mic (256 kbps combined). |
| Game / Discord / mic tracks | Implemented in source | Separate process-loopback game and Discord tracks plus mic; Discord has no standalone recorder and rings follow the replay window. Tracks can be muted and edited after capture. There is no capture opt-out toggle for Discord. |
| Crash buffer recovery | Implemented in source | Video orphan segments can be recovered or discarded after daemon restart. Audio rings are cleared on daemon start, so audio from a prior crash is not recovered. |
| Clip library and editor | Implemented in source | Game collections, rename, trim, speed, aspect, color/low-light, text, fades, track volume/mute, censor ranges, music, telemetry burn-in, and export are present. |
| AI-friendly CLI | Implemented in source | `list`, `inspect --json`, `frames`, `edit`, `publish`, and daemon controls exist. Inspect reports loud audio moments; edit accepts trim, named-track mute/volume, timed censor operations, music mix, and output path. Censor windows use source clip timestamps and are translated to the trimmed output. |
| Recording diagnostics | Implemented in source, host acceptance pending | NVML/system telemetry, PresentMon ETW frame-time samples, spaced audio peak timestamps, >50 ms frame-time auto-tags, and abnormal game-process exit markers are implemented. ETW values are omitted when PresentMon cannot read Windows presentation events. |
| Local server deployment files | Present | Compose and Nginx templates exist. They are not proof of the current Oracle deployment or Discord embed behavior. |

## Product features still missing or incomplete

| Priority | Gap | What the design promises | What the current code does |
| --- | --- | --- | --- |
| Medium | Distributable app | Install UI with the daemon and required runtime files | Tauri bundling is disabled and the daemon is not bundled as a sidecar. Release executables can be built from the repository. |

## Work that requires external acceptance, not more source features

- Run gameplay sessions in Star Citizen and Tarkov; measure FPS impact, VRAM, disk throughput, audio sync, replay boundaries, Alt-Tab behavior, and recovery.
- Upload a clip using a configured Fireshare token and verify the returned link, metadata, clipboard behavior, and Discord inline playback.
- Launch the packaged application on a clean Windows install and verify the daemon, FFmpeg, and NVENC runtime are discovered without the development checkout.
- Confirm PresentMon ETW access under the intended Windows account and check real frame-time values against a known game; locked-down Windows accounts may deny the required trace access.

## Scope note

The server integration in this repository is Oracle Fireshare. There is no Pira integration requirement to act on because the user said they do not know what Pira is.
