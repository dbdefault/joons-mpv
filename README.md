# joons-mpv

Lightweight Rust MCP module for desktop media playback and image/video viewing in JOONS 3.0 (`joons-desktop` category).

## Tools

### mpv Playback (`mpv.*`)
- `mpv.status`: Query running mpv state, media path, time, pause, volume, and speed.
- `mpv.open`: Launch or load a media file or URL via mpv named pipe IPC.
- `mpv.control`: Play, pause, stop, next, previous, or quit playback.
- `mpv.seek`: Seek relative or absolute playback position.
- `mpv.audio`: Adjust volume, mute, playback speed, or audio track.
- `mpv.subtitle`: Toggle subtitle visibility, delay, or track.
- `mpv.screenshot`: Capture the current frame to an image file.
- `mpv.command`: Send a raw mpv JSON IPC command array.

### Rust Image Viewer (`media.*`)
- `media.status`: Check Rust Image Viewer installation, GStreamer bundle, INI preset, and running process status.
- `media.open`: Open an image or video file in Rust Image Viewer (reuses single-instance pipe when running).
- `media.gallery`: Open a media folder for gallery or continuous strip inspection and optionally update `masonry_items_per_row` in `user.ini`.
- `media.control`: Send supported window control commands (for full interactive UI/hotkey control, pair with `joons-hands`).

## Build & Test

```bash
cargo test --locked
cargo build --release --locked
```

## Configuration

- `JOONS_MPV_EXE`: Path to `mpv.exe` (defaults to `%LOCALAPPDATA%\Programs\mpv\mpv.exe`).
- `JOONS_RIV_EXE`: Path to `rust-image-viewer.exe` (defaults to `%LOCALAPPDATA%\Programs\RustImageViewer\rust-image-viewer.exe`).
- `JOONS_MPV_IPC_EXE`: Remote helper executable path when dispatching over SSH.
- `JOONS_SSH_CONFIG`: Optional SSH config path for remote Windows targets.

## License

MIT
