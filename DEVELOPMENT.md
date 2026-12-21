# SynthClip Development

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

- Clips are named with game and capture date/time by default and can be renamed from the Clip Library.
- Clip Library organization supports logical folders and nested subfolders.
- The editor timeline exposes video, audio, and analytics lanes with per-track visibility.
- Audio censor ranges support silence, beep, and quack replacements.
- Game and Discord must eventually be captured as independent application audio sources; the current Windows desktop loopback still combines them and must not be represented as separate tracks until the capture backend supports it.
