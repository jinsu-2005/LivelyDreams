# Archived Feature: Import-Time Video Optimizer & Trimmer

## Why It Was Archived
Previously, the `+ Import` dialog exposed a `"Hardware Video Optimization"` re-encoding wizard (`1080p · 30 FPS`, `720p · 24 FPS`, `Trim Start`/`Trim End`) powered by Windows Media Foundation `IMFSourceReader` + `IMFSinkWriter` (`optimize_video_mf` in `crates/studio/src/transcode.rs`).

It was removed from the active `+ Import` workflow and the wallpaper card Download icon because:
- **Runtime DXVA decoding + per-wallpaper FPS cap + Pause When Maximized** already keep GPU usage low without lossily re-encoding imported files.
- Re-encoding via `IMFSinkWriter` stripped audio tracks, risked codec stalls, and made importing slow or confusing when triggered from an existing card.
- Every imported video is now copied cleanly and losslessly into its own managed folder inside the active library directory (`<Library>/<Clean Title>/wallpaper.<ext>`).

## Restoration Notes
- The underlying Media Foundation helper `optimize_video_mf` remains untouched in `crates/studio/src/transcode.rs` if an opt-in offline batch transcoding tool is ever desired in a future release.
- To restore safely, expose it only as a standalone **"Tools -> Batch Shrink Videos"** utility (never on the hover card tray or default `+ Import` modal), preserve audio streams, and write to a new file/folder only after explicit user confirmation.
