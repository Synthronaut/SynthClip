# SynthClip Feature Audit

This audit compares the product promises in `ARCHITECTURE.md` and `DEVELOPMENT.md` with the current Rust, TypeScript, and Tauri implementation. A source feature marked implemented still needs real capture testing where hardware, games, or server credentials are involved.

## Implemented product paths

| Area | Current state | Evidence / boundary |
| --- | --- | --- |
| Gameplay replay capture | Implemented in source | DXGI desktop capture, NV12 GPU processing, NVENC, segmented replay ring, save replay hotkey and UI control. Performance and real-game behavior remain unmeasured. |
| Manual session capture | Implemented in source | Start/stop control saves the session as a clip. Audio is staged as PCM WAV during the session and can consume roughly 2.1 GB/hour for three active tracks before muxing. |
| Game / Discord / mic tracks | Implemented in source | Separate process-loopback game and Discord tracks plus mic; Discord has no standalone recorder and rings follow the replay window. Tracks can be muted and edited after capture. There is no capture opt-out toggle for Discord. |
| Crash buffer recovery | Implemented in source | Video orphan segments can be recovered or discarded after daemon restart. Audio rings are cleared on daemon start, so audio from a prior crash is not recovered. |
| Clip library and editor | Broadly implemented | Game collections, rename, trim, speed, aspect, color/low-light, text, fades, track volume/mute, censor ranges, music, and export are present. The “burn telemetry” option currently writes a timestamp badge rather than measured telemetry. |
| CLI basics and Fireshare upload path | Partially implemented | `list`, `inspect`, `frames`, `edit` (trim/music), `publish`, and daemon controls exist. Upload credentials and a real upload/playback have not been verified. |
| Local server deployment files | Present | Compose and Nginx templates exist. They are not proof of the current Oracle deployment or Discord embed behavior. |

## Product features still missing or incomplete

| Priority | Gap | What the design promises | What the current code does |
| --- | --- | --- | --- |
| High | Per-game capture overrides | Optional resolution and FPS per game | Profile fields exist in config/types, but no UI controls or daemon application path uses them. |
| High | Useful telemetry burn-in | Burn a telemetry HUD onto exported clips | The editor adds a SynthClip clock badge only; no VRAM, temperature, utilization, or frame-time data is rendered. |
| High | CLI per-track audio editing | Mute/unmute named tracks and timed ranges | CLI `edit` supports trim, music, and output path only. Track-level editing exists in the desktop editor, not in the documented CLI interface. |
| Medium | Audio event inspection | Find loud audio peaks for laughter/shouting | `inspect` does not scan audio or report peak timestamps. |
| Medium | ETW frame-time capture | Record real game frame times and tag spikes over 50 ms | No ETW collection exists. Encoder latency is correctly labeled but is not game frame time. |
| Medium | SteamGridDB lookup | Use the configured API key to fetch game artwork | The key is stored in config/UI but is not used by the scanner. Existing art comes from manifests, known URLs, or local files. |
| Medium | Crash auto-tagging | Mark abnormal game exits on the clip timeline | Video orphan recovery exists, but the promised automatic last-10-seconds game-crash marker is not implemented. |
| Medium | MCP bridge | Optional local MCP tools in the architecture | No MCP server or tool registration exists; the CLI is the only local AI interface. |
| Medium | Distributable app | Install UI with the daemon and required runtime files | Tauri bundling is disabled and the daemon is not bundled as a sidecar. Release executables can be built from the repository. |
| Medium | UI publish action | A direct publish flow would be convenient | The UI currently tells the user to run the CLI publish command. Publishing is CLI-only. |

## Work that requires external acceptance, not more source features

- Run gameplay sessions in Star Citizen and Tarkov; measure FPS impact, VRAM, disk throughput, audio sync, replay boundaries, Alt-Tab behavior, and recovery.
- Upload a clip using a configured Fireshare token and verify the returned link, metadata, clipboard behavior, and Discord inline playback.
- Launch the packaged application on a clean Windows install and verify the daemon, FFmpeg, and NVENC runtime are discovered without the development checkout.

## Scope note

The server integration in this repository is Oracle Fireshare. There is no Pira integration requirement to act on because the user said they do not know what Pira is.
