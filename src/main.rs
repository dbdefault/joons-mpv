use serde_json::{Value, json};
use std::env;
use std::fs::OpenOptions;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DEFAULT_PIPE: &str = r"\\.\pipe\joons-mpv";
const RIV_SINGLE_INSTANCE_PIPE: &str = r"\\.\pipe\RustImageViewer_SingleInstance_A7F3B2C1.sock";
const DEFAULT_IPC_EXE: &str = "joons-mpv.exe";
const DEFAULT_SSH_CONFIG: &str = "/var/lib/j3gateway/.ssh/config";
const CALL_TIMEOUT: Duration = Duration::from_secs(15);

const RIV_SUPPORTED_EXTS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "gif", "psd", "tiff", "tif", "bmp", "ico",
    "mp4", "mkv", "webm", "avi", "mov", "wmv", "flv", "m4v", "3gp", "ogv",
];

fn pc_prop() -> Value {
    json!({
        "type": "string",
        "enum": ["JOONS-BRAIN", "JOONS-LAPTOP"],
        "description": "Target Windows PC (default: JOONS-BRAIN)"
    })
}

fn read_only_annotations() -> Value {
    json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false
    })
}

fn action_annotations() -> Value {
    json!({
        "readOnlyHint": false,
        "destructiveHint": false,
        "idempotentHint": false,
        "openWorldHint": false
    })
}

fn catalog() -> Value {
    json!([
        {
            "name": "mpv.status",
            "description": "Get current mpv playback status (file, title, playing, position, duration, volume, mute, speed, subtitles, playlist) on JOONS-BRAIN or JOONS-LAPTOP.",
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": { "pc": pc_prop() },
                "additionalProperties": false
            }
        },
        {
            "name": "mpv.open",
            "description": "Open or queue a media file path or URL in mpv on JOONS-BRAIN or JOONS-LAPTOP (starts mpv if not running).",
            "annotations": action_annotations(),
            "inputSchema": {
                "type": "object",
                "required": ["target"],
                "properties": {
                    "pc": pc_prop(),
                    "target": { "type": "string", "description": "Local file path or URL to play" },
                    "mode": { "type": "string", "enum": ["replace", "append-play"], "description": "replace (default) or append-play" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mpv.control",
            "description": "Control mpv playback: play, pause, toggle, stop, next, prev, or quit.",
            "annotations": action_annotations(),
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "pc": pc_prop(),
                    "action": { "type": "string", "enum": ["play", "pause", "toggle", "stop", "next", "prev", "quit"] }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mpv.seek",
            "description": "Seek mpv to an absolute position (seconds) or by a relative offset (seconds).",
            "annotations": action_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pc": pc_prop(),
                    "position": { "type": "number", "minimum": 0, "description": "Absolute position in seconds" },
                    "offset": { "type": "number", "description": "Relative offset in seconds (negative for rewind)" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mpv.audio",
            "description": "Adjust mpv volume (0-150), mute state, and/or playback speed (0.1-4.0).",
            "annotations": action_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pc": pc_prop(),
                    "volume": { "type": "number", "minimum": 0, "maximum": 150 },
                    "muted": { "type": "boolean" },
                    "speed": { "type": "number", "minimum": 0.1, "maximum": 4.0 }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mpv.subtitle",
            "description": "Control mpv subtitles: visibility, delay offset (seconds), or subtitle track id/auto/no.",
            "annotations": action_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pc": pc_prop(),
                    "visible": { "type": "boolean" },
                    "delay": { "type": "number", "description": "Subtitle delay in seconds" },
                    "track": { "type": "string", "description": "Track ID (e.g. '1', 'auto', 'no')" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mpv.screenshot",
            "description": "Capture the current mpv video frame to an image file on the target PC and return its path.",
            "annotations": action_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pc": pc_prop(),
                    "path": { "type": "string", "description": "Optional full output path (.png/.jpg/.webp); defaults to temp folder" },
                    "mode": { "type": "string", "enum": ["subtitles", "video", "window"], "description": "Capture mode (default: subtitles)" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "mpv.command",
            "description": "Send a raw mpv JSON IPC command array (e.g. ['get_property', 'chapter-list']) to running mpv.",
            "annotations": action_annotations(),
            "inputSchema": {
                "type": "object",
                "required": ["command"],
                "properties": {
                    "pc": pc_prop(),
                    "command": { "type": "array", "minItems": 1, "description": "mpv IPC command array" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "media.status",
            "description": "Check Rust Image Viewer installation, running process status (PID, RAM, window title), single-instance pipe, GStreamer runtime, and INI preset path on JOONS-BRAIN or JOONS-LAPTOP.",
            "annotations": read_only_annotations(),
            "inputSchema": {
                "type": "object",
                "properties": { "pc": pc_prop() },
                "additionalProperties": false
            }
        },
        {
            "name": "media.open",
            "description": "Open a supported image or video file in Rust Image Viewer on JOONS-BRAIN or JOONS-LAPTOP. Uses the single-instance named pipe when already running to avoid duplicate windows.",
            "annotations": action_annotations(),
            "inputSchema": {
                "type": "object",
                "required": ["path"],
                "properties": {
                    "pc": pc_prop(),
                    "path": { "type": "string", "description": "Absolute Windows path to a supported image or video file" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "media.gallery",
            "description": "Open a folder (or media file) in Rust Image Viewer for Masonry or Long Strip multi-item browsing. Optionally updates masonry_items_per_row in user.ini (with timestamp backup) before opening.",
            "annotations": action_annotations(),
            "inputSchema": {
                "type": "object",
                "required": ["path"],
                "properties": {
                    "pc": pc_prop(),
                    "path": { "type": "string", "description": "Absolute Windows path to a folder or supported media file" },
                    "mode": { "type": "string", "enum": ["masonry", "long_strip"], "description": "Target gallery layout hint (default: masonry)" },
                    "columns": { "type": "integer", "minimum": 2, "maximum": 100, "description": "Optional Masonry columns (masonry_items_per_row in user.ini)" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "media.control",
            "description": "Send a background control shortcut (play_pause, mute, next, prev, fullscreen, close) to a running Rust Image Viewer window without stealing focus.",
            "annotations": action_annotations(),
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "pc": pc_prop(),
                    "action": { "type": "string", "enum": ["play_pause", "mute", "next", "prev", "fullscreen", "close"] }
                },
                "additionalProperties": false
            }
        }
    ])
}

fn pipe_name() -> String {
    env::var("JOONS_MPV_PIPE").unwrap_or_else(|_| DEFAULT_PIPE.into())
}

fn local_program_exe(rel: &str) -> String {
    if let Ok(base) = env::var("LOCALAPPDATA") {
        format!(r"{base}\Programs\{rel}")
    } else {
        format!(r"C:\Program Files\{rel}")
    }
}

fn mpv_exe() -> String {
    env::var("JOONS_MPV_EXE").unwrap_or_else(|_| local_program_exe(r"mpv\mpv.exe"))
}

fn pipe_send(pipe: &str, commands: &[Value]) -> Result<Vec<Value>, String> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(pipe)
        .map_err(|e| format!("mpv IPC pipe not available ({pipe}): {e}"))?;

    let mut reader = BufReader::new(file.try_clone().map_err(|e| format!("pipe clone failed: {e}"))?);
    let mut results = Vec::with_capacity(commands.len());

    for (idx, cmd) in commands.iter().enumerate() {
        let req_id = (idx as i64) + 1;
        let msg = json!({ "command": cmd, "request_id": req_id });
        writeln!(file, "{msg}").map_err(|e| format!("pipe write failed: {e}"))?;
        file.flush().map_err(|e| format!("pipe flush failed: {e}"))?;

        let mut line = String::new();
        loop {
            line.clear();
            let n = reader
                .read_line(&mut line)
                .map_err(|e| format!("pipe read failed: {e}"))?;
            if n == 0 {
                return Err("mpv IPC pipe closed before reply".into());
            }
            if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                if v.get("request_id").and_then(Value::as_i64) == Some(req_id) {
                    results.push(v);
                    break;
                }
            }
        }
    }
    Ok(results)
}

fn ensure_mpv_running(pipe: &str, initial_target: Option<&str>) -> Result<bool, String> {
    if OpenOptions::new().read(true).write(true).open(pipe).is_ok() {
        return Ok(false);
    }
    let exe = mpv_exe();
    let mut cmd = Command::new(&exe);
    cmd.args([
        "--idle=yes",
        "--keep-open=yes",
        &format!("--input-ipc-server={pipe}"),
    ]);
    if let Some(t) = initial_target {
        cmd.arg(t);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to start mpv ({exe}): {e}"))?;

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if OpenOptions::new().read(true).write(true).open(pipe).is_ok() {
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    Err(format!("mpv started but IPC pipe did not appear within 5s ({pipe})"))
}

fn run_local_ipc(req: &Value) -> Result<Value, (&'static str, String)> {
    let pipe = pipe_name();
    let op = req["op"].as_str().unwrap_or("");
    match op {
        "status" => {
            let props = [
                "path",
                "media-title",
                "pause",
                "time-pos",
                "duration",
                "volume",
                "mute",
                "speed",
                "sub-visibility",
                "playlist-pos",
                "playlist-count",
            ];
            let cmds: Vec<Value> = props.iter().map(|p| json!(["get_property", p])).collect();
            match pipe_send(&pipe, &cmds) {
                Ok(replies) => {
                    let mut map = serde_json::Map::new();
                    map.insert("running".into(), json!(true));
                    map.insert("pipe".into(), json!(pipe));
                    for (prop, rep) in props.iter().zip(replies.iter()) {
                        let val = if rep["error"].as_str() == Some("success") {
                            rep.get("data").cloned().unwrap_or(Value::Null)
                        } else {
                            Value::Null
                        };
                        map.insert((*prop).into(), val);
                    }
                    Ok(Value::Object(map))
                }
                Err(_) => Ok(json!({ "running": false, "pipe": pipe })),
            }
        }
        "open" => {
            let target = req["target"]
                .as_str()
                .ok_or(("INVALID_ARGUMENTS", "missing target".into()))?;
            let mode = req["mode"].as_str().unwrap_or("replace");
            let launched = ensure_mpv_running(&pipe, Some(target))
                .map_err(|e| ("MPV_IPC_ERROR", e))?;
            if !launched {
                let rep = pipe_send(&pipe, &[json!(["loadfile", target, mode])])
                    .map_err(|e| ("MPV_IPC_ERROR", e))?;
                let err = rep[0]["error"].as_str().unwrap_or("unknown");
                if err != "success" {
                    return Err(("MPV_IPC_ERROR", format!("loadfile failed: {err}")));
                }
            }
            Ok(json!({ "opened": true, "launched_new": launched, "target": target, "mode": mode }))
        }
        "batch" => {
            let cmds = req["commands"]
                .as_array()
                .ok_or(("INVALID_ARGUMENTS", "missing commands array".into()))?;
            let replies = pipe_send(&pipe, cmds).map_err(|e| ("MPV_IPC_ERROR", e))?;
            for rep in &replies {
                if let Some(err) = rep["error"].as_str() {
                    if err != "success" {
                        return Err(("MPV_IPC_ERROR", format!("mpv error: {err}")));
                    }
                }
            }
            Ok(json!({ "replies": replies }))
        }
        "screenshot" => {
            let mode = req["mode"].as_str().unwrap_or("subtitles");
            let path = match req.get("path").and_then(Value::as_str) {
                Some(p) if !p.trim().is_empty() => p.trim().to_string(),
                _ => {
                    let ts = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    env::temp_dir()
                        .join(format!("joons-mpv-shot-{ts}.png"))
                        .to_string_lossy()
                        .into_owned()
                }
            };
            let replies = pipe_send(&pipe, &[json!(["screenshot-to-file", path, mode])])
                .map_err(|e| ("MPV_IPC_ERROR", e))?;
            let err = replies[0]["error"].as_str().unwrap_or("unknown");
            if err != "success" {
                return Err(("MPV_IPC_ERROR", format!("screenshot failed: {err}")));
            }
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            Ok(json!({ "saved": true, "path": path, "mode": mode, "bytes": size }))
        }
        "riv_status" => riv_local_status(),
        "riv_open" => {
            let path = req["path"]
                .as_str()
                .ok_or(("INVALID_ARGUMENTS", "missing path".into()))?;
            riv_local_open(path)
        }
        "riv_gallery" => {
            let path = req["path"]
                .as_str()
                .ok_or(("INVALID_ARGUMENTS", "missing path".into()))?;
            let mode = req["mode"].as_str().unwrap_or("masonry");
            let cols = req.get("columns").and_then(Value::as_u64);
            riv_local_gallery(path, mode, cols)
        }
        "riv_control" => {
            let action = req["action"]
                .as_str()
                .ok_or(("INVALID_ARGUMENTS", "missing action".into()))?;
            riv_local_control(action)
        }
        _ => Err(("INVALID_ARGUMENTS", format!("unknown ipc op: {op}"))),
    }
}

fn riv_exe() -> String {
    env::var("JOONS_RIV_EXE")
        .unwrap_or_else(|_| local_program_exe(r"RustImageViewer\rust-image-viewer.exe"))
}

fn is_abs_win_path(p: &str) -> bool {
    let b = p.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
        || (b.len() >= 5 && b[0] == b'\\' && b[1] == b'\\')
}

fn is_supported_riv_ext(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            let low = e.to_ascii_lowercase();
            RIV_SUPPORTED_EXTS.contains(&low.as_str())
        })
        .unwrap_or(false)
}

fn riv_ini_path() -> Option<std::path::PathBuf> {
    env::var_os("APPDATA").map(|a| {
        std::path::PathBuf::from(a)
            .join("rust-image-viewer")
            .join("presets")
            .join("user.ini")
    })
}

fn riv_probe_processes() -> Value {
    let ps = "Get-Process -Name 'rust-image-viewer' -ErrorAction SilentlyContinue | ForEach-Object { [PSCustomObject]@{ pid=$_.Id; ram_mb=[math]::Round($_.WorkingSet64/1MB,1); title=$_.MainWindowTitle; hwnd=$_.MainWindowHandle.ToInt64() } } | ConvertTo-Json -Compress";
    match Command::new("powershell")
        .args(["-NoProfile", "-Command", ps])
        .output()
    {
        Ok(out) if out.status.success() => {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if s.is_empty() {
                json!([])
            } else if let Ok(v) = serde_json::from_str::<Value>(&s) {
                if v.is_array() { v } else { json!([v]) }
            } else {
                json!([])
            }
        }
        _ => json!([]),
    }
}

fn riv_local_status() -> Result<Value, (&'static str, String)> {
    let exe = riv_exe();
    let exe_path = std::path::Path::new(&exe);
    let installed = exe_path.is_file();
    let gstreamer = exe_path
        .parent()
        .map(|d| d.join("gstreamer").is_dir())
        .unwrap_or(false);
    let procs = riv_probe_processes();
    let running = procs.as_array().map(|a| !a.is_empty()).unwrap_or(false);
    let pipe_ready = OpenOptions::new()
        .write(true)
        .open(RIV_SINGLE_INSTANCE_PIPE)
        .is_ok();
    let ini = riv_ini_path();
    let ini_exists = ini.as_ref().map(|p| p.is_file()).unwrap_or(false);
    Ok(json!({
        "installed": installed,
        "exe": exe,
        "gstreamer_bundled": gstreamer,
        "running": running,
        "single_instance_pipe_ready": pipe_ready,
        "processes": procs,
        "ini_path": ini.map(|p| p.to_string_lossy().into_owned()),
        "ini_exists": ini_exists
    }))
}

fn riv_forward_or_launch(file_path: &std::path::Path) -> Result<(bool, bool), (&'static str, String)> {
    let exe = riv_exe();
    if !std::path::Path::new(&exe).is_file() {
        return Err(("VIEWER_NOT_INSTALLED", format!("rust-image-viewer.exe not found at {exe}")));
    }
    if let Ok(mut pipe) = OpenOptions::new().write(true).open(RIV_SINGLE_INSTANCE_PIPE) {
        let payload = format!("OPEN:{}\n", file_path.to_string_lossy());
        if pipe.write_all(payload.as_bytes()).is_ok() && pipe.flush().is_ok() {
            return Ok((false, true));
        }
    }
    Command::new(&exe)
        .arg(file_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| ("EXEC_ERROR", format!("failed to launch rust-image-viewer: {e}")))?;
    Ok((true, false))
}

fn riv_local_open(path_str: &str) -> Result<Value, (&'static str, String)> {
    let p = std::path::Path::new(path_str);
    if !p.exists() {
        return Err(("PATH_NOT_FOUND", format!("path does not exist: {path_str}")));
    }
    if !p.is_file() {
        return Err(("INVALID_ARGUMENTS", "media.open requires a file path (use media.gallery for folders)".into()));
    }
    if !is_supported_riv_ext(p) {
        return Err(("UNSUPPORTED_FORMAT", format!("unsupported media extension for Rust Image Viewer: {path_str}")));
    }
    let (launched_new, forwarded_via_pipe) = riv_forward_or_launch(p)?;
    Ok(json!({
        "opened": true,
        "path": path_str,
        "launched_new": launched_new,
        "forwarded_via_pipe": forwarded_via_pipe
    }))
}

fn update_riv_ini_columns(cols: u64) -> Result<Option<String>, (&'static str, String)> {
    let Some(ini) = riv_ini_path() else {
        return Ok(None);
    };
    if let Some(parent) = ini.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let existing = if ini.is_file() {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let bak = ini.with_file_name(format!("user.ini.bak-{ts}"));
        let _ = std::fs::copy(&ini, &bak);
        std::fs::read_to_string(&ini).unwrap_or_default()
    } else {
        String::new()
    };
    let mut replaced = false;
    let mut out_lines: Vec<String> = existing
        .lines()
        .map(|l| {
            if l.trim_start().starts_with("masonry_items_per_row") {
                replaced = true;
                format!("masonry_items_per_row = {cols}")
            } else {
                l.to_string()
            }
        })
        .collect();
    if !replaced {
        out_lines.push(format!("masonry_items_per_row = {cols}"));
    }
    std::fs::write(&ini, out_lines.join("\n") + "\n")
        .map_err(|e| ("IO_ERROR", format!("failed to update user.ini: {e}")))?;
    Ok(Some(ini.to_string_lossy().into_owned()))
}

fn riv_local_gallery(path_str: &str, mode: &str, cols: Option<u64>) -> Result<Value, (&'static str, String)> {
    let p = std::path::Path::new(path_str);
    if !p.exists() {
        return Err(("PATH_NOT_FOUND", format!("path does not exist: {path_str}")));
    }
    let (open_target, media_count) = if p.is_dir() {
        let mut items: Vec<std::path::PathBuf> = std::fs::read_dir(p)
            .map_err(|e| ("IO_ERROR", format!("failed to read folder: {e}")))?
            .flatten()
            .map(|e| e.path())
            .filter(|fp| fp.is_file() && is_supported_riv_ext(fp))
            .collect();
        items.sort();
        let count = items.len();
        let first = items
            .into_iter()
            .next()
            .ok_or(("NO_MEDIA_FOUND", format!("no supported image or video files found in {path_str}")))?;
        (first, count)
    } else {
        if !is_supported_riv_ext(p) {
            return Err(("UNSUPPORTED_FORMAT", format!("unsupported media extension: {path_str}")));
        }
        (p.to_path_buf(), 1)
    };
    let ini_updated = if let Some(c) = cols {
        update_riv_ini_columns(c)?
    } else {
        None
    };
    let (launched_new, forwarded_via_pipe) = riv_forward_or_launch(&open_target)?;
    Ok(json!({
        "opened": true,
        "folder_or_path": path_str,
        "opened_file": open_target.to_string_lossy(),
        "media_count": media_count,
        "mode_requested": mode,
        "columns_applied": cols,
        "ini_updated": ini_updated,
        "launched_new": launched_new,
        "forwarded_via_pipe": forwarded_via_pipe,
        "layout_note": "Rust Image Viewer indexes the whole folder automatically; switch between Masonry and Long Strip in fullscreen via bottom-right mode toggle or hands UI."
    }))
}

fn riv_local_control(action: &str) -> Result<Value, (&'static str, String)> {
    let vk: u32 = match action {
        "play_pause" => 0x20,  // VK_SPACE
        "mute" => 0x4D,        // 'M'
        "next" => 0x27,        // VK_RIGHT
        "prev" => 0x25,        // VK_LEFT
        "fullscreen" => 0x7A,  // VK_F11
        "close" => 0x00,       // WM_CLOSE
        _ => return Err(("INVALID_ARGUMENTS", format!("unsupported action: {action}"))),
    };
    let ps = if action == "close" {
        r#"
$p = Get-Process -Name 'rust-image-viewer' -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $p) { Write-Output 'NOT_RUNNING'; exit 0 }
$null = $p.CloseMainWindow()
Write-Output ("SENT pid=" + $p.Id)
"#
        .to_string()
    } else {
        format!(
            r#"
$p = Get-Process -Name 'rust-image-viewer' -ErrorAction SilentlyContinue | Where-Object {{ $_.MainWindowHandle -ne 0 }} | Select-Object -First 1
if (-not $p) {{ Write-Output 'NOT_RUNNING'; exit 0 }}
Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; public class WinMsg {{ [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam); }}'
$h = $p.MainWindowHandle
[void][WinMsg]::PostMessage($h, 0x0100, [IntPtr]{vk}, [IntPtr]0)
[void][WinMsg]::PostMessage($h, 0x0101, [IntPtr]{vk}, [IntPtr]0)
Write-Output ("SENT pid=" + $p.Id)
"#
        )
    };
    let out = Command::new("powershell")
        .args(["-NoProfile", "-Command", &ps])
        .output()
        .map_err(|e| ("EXEC_ERROR", format!("failed to send control message: {e}")))?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text == "NOT_RUNNING" {
        return Err(("VIEWER_NOT_RUNNING", "rust-image-viewer is not running on target PC".into()));
    }
    Ok(json!({ "sent": true, "action": action, "delivery": "background_postmessage", "detail": text }))
}

fn resolve_target(args: &Value) -> Result<(&'static str, &'static str), (&'static str, String)> {
    const ALLOWED: &str = r#"["JOONS-BRAIN", "JOONS-LAPTOP"]"#;
    let raw = match args.get("pc") {
        None => "JOONS-BRAIN",
        Some(v) => v.as_str().ok_or_else(|| {
            ("INVALID_ARGUMENTS", format!("pc must be one of {ALLOWED}, got {v}"))
        })?,
    };
    match raw {
        "JOONS-BRAIN" => Ok(("JOONS-BRAIN", "joons-brain")),
        "JOONS-LAPTOP" => Ok(("JOONS-LAPTOP", "joons-laptop")),
        _ => Err((
            "INVALID_ARGUMENTS",
            format!("pc must be one of {ALLOWED}, got {raw:?}"),
        )),
    }
}

fn build_ipc_payload(name: &str, args: &Value) -> Result<Value, (&'static str, String)> {
    match name {
        "mpv.status" => Ok(json!({ "op": "status" })),
        "mpv.open" => {
            let target = args
                .get("target")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(("INVALID_ARGUMENTS", "target is required".into()))?;
            let mode = args.get("mode").and_then(Value::as_str).unwrap_or("replace");
            if mode != "replace" && mode != "append-play" {
                return Err(("INVALID_ARGUMENTS", "mode must be 'replace' or 'append-play'".into()));
            }
            Ok(json!({ "op": "open", "target": target, "mode": mode }))
        }
        "mpv.control" => {
            let action = args
                .get("action")
                .and_then(Value::as_str)
                .ok_or(("INVALID_ARGUMENTS", "action is required".into()))?;
            let cmd = match action {
                "play" => json!(["set_property", "pause", false]),
                "pause" => json!(["set_property", "pause", true]),
                "toggle" => json!(["cycle", "pause"]),
                "stop" => json!(["stop"]),
                "next" => json!(["playlist-next", "weak"]),
                "prev" => json!(["playlist-prev", "weak"]),
                "quit" => json!(["quit"]),
                _ => return Err(("INVALID_ARGUMENTS", format!("invalid action: {action}"))),
            };
            Ok(json!({ "op": "batch", "commands": [cmd] }))
        }
        "mpv.seek" => {
            let pos = args.get("position").and_then(Value::as_f64);
            let off = args.get("offset").and_then(Value::as_f64);
            let cmd = match (pos, off) {
                (Some(p), None) if p >= 0.0 => json!(["seek", p, "absolute"]),
                (None, Some(o)) => json!(["seek", o, "relative"]),
                _ => return Err(("INVALID_ARGUMENTS", "provide either position (>=0) or offset".into())),
            };
            Ok(json!({ "op": "batch", "commands": [cmd] }))
        }
        "mpv.audio" => {
            let mut cmds = Vec::new();
            if let Some(v) = args.get("volume").and_then(Value::as_f64) {
                if !(0.0..=150.0).contains(&v) {
                    return Err(("INVALID_ARGUMENTS", "volume must be 0..=150".into()));
                }
                cmds.push(json!(["set_property", "volume", v]));
            }
            if let Some(m) = args.get("muted").and_then(Value::as_bool) {
                cmds.push(json!(["set_property", "mute", m]));
            }
            if let Some(s) = args.get("speed").and_then(Value::as_f64) {
                if !(0.1..=4.0).contains(&s) {
                    return Err(("INVALID_ARGUMENTS", "speed must be 0.1..=4.0".into()));
                }
                cmds.push(json!(["set_property", "speed", s]));
            }
            if cmds.is_empty() {
                return Err(("INVALID_ARGUMENTS", "provide volume, muted, and/or speed".into()));
            }
            Ok(json!({ "op": "batch", "commands": cmds }))
        }
        "mpv.subtitle" => {
            let mut cmds = Vec::new();
            if let Some(v) = args.get("visible").and_then(Value::as_bool) {
                cmds.push(json!(["set_property", "sub-visibility", v]));
            }
            if let Some(d) = args.get("delay").and_then(Value::as_f64) {
                cmds.push(json!(["set_property", "sub-delay", d]));
            }
            if let Some(t) = args.get("track").and_then(Value::as_str) {
                cmds.push(json!(["set_property", "sid", t]));
            }
            if cmds.is_empty() {
                return Err(("INVALID_ARGUMENTS", "provide visible, delay, and/or track".into()));
            }
            Ok(json!({ "op": "batch", "commands": cmds }))
        }
        "mpv.screenshot" => {
            let mode = args.get("mode").and_then(Value::as_str).unwrap_or("subtitles");
            if !matches!(mode, "subtitles" | "video" | "window") {
                return Err(("INVALID_ARGUMENTS", "mode must be subtitles, video, or window".into()));
            }
            let path = args.get("path").and_then(Value::as_str);
            Ok(json!({ "op": "screenshot", "mode": mode, "path": path }))
        }
        "mpv.command" => {
            let command = args
                .get("command")
                .and_then(Value::as_array)
                .filter(|a| !a.is_empty())
                .ok_or(("INVALID_ARGUMENTS", "non-empty command array is required".into()))?;
            Ok(json!({ "op": "batch", "commands": [Value::Array(command.clone())] }))
        }
        "media.status" => Ok(json!({ "op": "riv_status" })),
        "media.open" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(("INVALID_ARGUMENTS", "path is required".into()))?;
            if !is_abs_win_path(path) {
                return Err((
                    "INVALID_ARGUMENTS",
                    format!("path must be an absolute Windows path, got {path:?}"),
                ));
            }
            Ok(json!({ "op": "riv_open", "path": path }))
        }
        "media.gallery" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(("INVALID_ARGUMENTS", "path is required".into()))?;
            if !is_abs_win_path(path) {
                return Err((
                    "INVALID_ARGUMENTS",
                    format!("path must be an absolute Windows path, got {path:?}"),
                ));
            }
            let mode = args.get("mode").and_then(Value::as_str).unwrap_or("masonry");
            if !matches!(mode, "masonry" | "long_strip") {
                return Err(("INVALID_ARGUMENTS", "mode must be 'masonry' or 'long_strip'".into()));
            }
            let columns = match args.get("columns") {
                None => None,
                Some(v) => {
                    let c = v.as_u64().filter(|&n| (2..=100).contains(&n)).ok_or((
                        "INVALID_ARGUMENTS",
                        "columns must be an integer in 2..=100".into(),
                    ))?;
                    Some(c)
                }
            };
            Ok(json!({ "op": "riv_gallery", "path": path, "mode": mode, "columns": columns }))
        }
        "media.control" => {
            let action = args
                .get("action")
                .and_then(Value::as_str)
                .ok_or(("INVALID_ARGUMENTS", "action is required".into()))?;
            if !matches!(action, "play_pause" | "mute" | "next" | "prev" | "fullscreen" | "close") {
                return Err((
                    "INVALID_ARGUMENTS",
                    format!("action must be play_pause, mute, next, prev, fullscreen, or close; got {action:?}"),
                ));
            }
            Ok(json!({ "op": "riv_control", "action": action }))
        }
        _ => Err(("UNKNOWN_TOOL", format!("unknown tool: {name}"))),
    }
}

fn invoke_remote_ipc(ssh_alias: &str, payload: &Value) -> Result<Value, (&'static str, String)> {
    let ssh_cfg = env::var("JOONS_SSH_CONFIG").unwrap_or_else(|_| DEFAULT_SSH_CONFIG.into());
    let remote_exe = env::var("JOONS_MPV_IPC_EXE").unwrap_or_else(|_| DEFAULT_IPC_EXE.into());
    let remote_cmd = format!(r#""{remote_exe}" --ipc"#);

    let mut child = Command::new("ssh")
        .args([
            "-F",
            &ssh_cfg,
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            ssh_alias,
            &remote_cmd,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| ("EXEC_ERROR", format!("failed to launch ssh mpv bridge: {e}")))?;

    if let Some(mut stdin) = child.stdin.take() {
        let line = format!("{payload}\n");
        let _ = stdin.write_all(line.as_bytes());
    }

    let deadline = Instant::now() + CALL_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(("TIMEOUT", "mpv ipc call timed out after 15s".into()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => return Err(("EXEC_ERROR", format!("wait failed: {e}"))),
        }
    }

    let mut stdout = String::new();
    let mut stderr = String::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_string(&mut stdout);
    }
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_string(&mut stderr);
    }
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        let msg = stderr.trim();
        return Err((
            "UPSTREAM_ERROR",
            if msg.is_empty() {
                "empty response from mpv bridge".into()
            } else {
                msg.chars().take(300).collect()
            },
        ));
    }

    let parsed: Value = serde_json::from_str(trimmed).map_err(|e| {
        ("UPSTREAM_ERROR", format!("invalid JSON from mpv bridge: {e}"))
    })?;
    if parsed["ok"].as_bool() == Some(true) {
        Ok(parsed["data"].clone())
    } else {
        let msg = parsed["message"]
            .as_str()
            .unwrap_or("mpv ipc bridge error")
            .to_string();
        Err(("MPV_IPC_ERROR", msg))
    }
}

fn call_tool(params: &Value) -> Result<Value, (&'static str, String)> {
    let name = params["name"]
        .as_str()
        .ok_or(("INVALID_ARGUMENTS", "missing tool name".into()))?;
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return Err(("INVALID_ARGUMENTS", "arguments must be an object".into()));
    }
    let (pc_name, ssh_alias) = resolve_target(&args)?;
    let payload = build_ipc_payload(name, &args)?;
    let data = invoke_remote_ipc(ssh_alias, &payload)?;
    Ok(json!({ "target_pc": pc_name, "mpv": data }))
}

fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn handle_line(tools: &Value, line: &str) -> Option<Value> {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return Some(rpc_error(&Value::Null, -32700, "Parse error")),
    };
    let id = req.get("id")?;
    let method = match req.get("method").and_then(Value::as_str) {
        Some(m) => m,
        None => return Some(rpc_error(id, -32600, "Invalid Request")),
    };
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
    let result = match method {
        "initialize" => {
            let version = params["protocolVersion"]
                .as_str()
                .filter(|v| matches!(*v, "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25"))
                .unwrap_or("2025-06-18");
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "joons-mpv", "version": env!("CARGO_PKG_VERSION") }
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools }),
        "tools/call" => {
            let body = match call_tool(&params) {
                Ok(data) => json!({ "ok": true, "data": data }),
                Err((code, msg)) => json!({ "ok": false, "error_code": code, "message": msg }),
            };
            json!({
                "isError": body["ok"] == false,
                "content": [{ "type": "text", "text": body.to_string() }],
                "structuredContent": body
            })
        }
        _ => return Some(rpc_error(id, -32601, "Method not found")),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn main() -> io::Result<()> {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|a| a == "--ipc") {
        let mut input = String::new();
        io::stdin().read_to_string(&mut input)?;
        let out = match serde_json::from_str::<Value>(input.trim()) {
            Ok(req) => match run_local_ipc(&req) {
                Ok(data) => json!({ "ok": true, "data": data }),
                Err((code, msg)) => json!({ "ok": false, "error_code": code, "message": msg }),
            },
            Err(e) => json!({ "ok": false, "error_code": "INVALID_JSON", "message": e.to_string() }),
        };
        println!("{out}");
        return Ok(());
    }

    let tools = catalog();
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = handle_line(&tools, &line) {
            writeln!(out, "{resp}")?;
            out.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_has_twelve_tools() {
        assert_eq!(catalog().as_array().unwrap().len(), 12);
    }

    #[test]
    fn catalog_declares_annotations() {
        let catalog = catalog();
        let tools = catalog.as_array().unwrap();
        let read_only = json!({
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        });
        let action = json!({
            "readOnlyHint": false,
            "destructiveHint": false,
            "idempotentHint": false,
            "openWorldHint": false
        });
        let expected = [
            ("mpv.status", true),
            ("mpv.open", false),
            ("mpv.control", false),
            ("mpv.seek", false),
            ("mpv.audio", false),
            ("mpv.subtitle", false),
            ("mpv.screenshot", false),
            ("mpv.command", false),
            ("media.status", true),
            ("media.open", false),
            ("media.gallery", false),
            ("media.control", false),
        ];
        assert_eq!(tools.len(), expected.len());
        for (name, is_read_only) in expected {
            let tool = tools
                .iter()
                .find(|tool| tool["name"].as_str() == Some(name))
                .unwrap_or_else(|| panic!("missing tool {name}"));
            let expected_annotations = if is_read_only {
                read_only.clone()
            } else {
                action.clone()
            };
            assert_eq!(tool["annotations"], expected_annotations, "{name}");
        }
    }

    #[test]
    fn resolves_only_exact_targets() {
        assert_eq!(resolve_target(&json!({})).unwrap(), ("JOONS-BRAIN", "joons-brain"));
        assert_eq!(
            resolve_target(&json!({"pc": "JOONS-BRAIN"})).unwrap(),
            ("JOONS-BRAIN", "joons-brain")
        );
        assert_eq!(
            resolve_target(&json!({"pc": "JOONS-LAPTOP"})).unwrap(),
            ("JOONS-LAPTOP", "joons-laptop")
        );
        for bad in [
            json!({"pc": "joons-brain"}),
            json!({"pc": "joons-laptop"}),
            json!({"pc": "BRAIN"}),
            json!({"pc": "LAPTOP"}),
            json!({"pc": "JOONS-SOUL"}),
            json!({"pc": ""}),
            json!({"pc": 1}),
        ] {
            let (code, message) = resolve_target(&bad).unwrap_err();
            assert_eq!(code, "INVALID_ARGUMENTS");
            assert!(message.contains(r#"["JOONS-BRAIN", "JOONS-LAPTOP"]"#), "{message}");
        }
    }

    #[test]
    fn builds_valid_mpv_payloads() {
        assert_eq!(
            build_ipc_payload("mpv.control", &json!({"action": "pause"})).unwrap(),
            json!({"op": "batch", "commands": [["set_property", "pause", true]]})
        );
        assert_eq!(
            build_ipc_payload("mpv.seek", &json!({"position": 930})).unwrap(),
            json!({"op": "batch", "commands": [["seek", 930.0, "absolute"]]})
        );
        assert!(build_ipc_payload("mpv.seek", &json!({})).is_err());
        assert!(build_ipc_payload("mpv.audio", &json!({"volume": 200})).is_err());
        assert_eq!(
            build_ipc_payload("media.status", &json!({})).unwrap(),
            json!({"op": "riv_status"})
        );
        assert!(build_ipc_payload("media.open", &json!({"path": "relative.png"})).is_err());
        assert_eq!(
            build_ipc_payload("media.open", &json!({"path": r"C:\tmp\a.png"})).unwrap(),
            json!({"op": "riv_open", "path": r"C:\tmp\a.png"})
        );
        assert!(build_ipc_payload("media.gallery", &json!({"path": r"C:\tmp", "columns": 1})).is_err());
        assert_eq!(
            build_ipc_payload("media.gallery", &json!({"path": r"C:\tmp", "mode": "long_strip", "columns": 4})).unwrap(),
            json!({"op": "riv_gallery", "path": r"C:\tmp", "mode": "long_strip", "columns": 4})
        );
        assert!(build_ipc_payload("media.control", &json!({"action": "bogus"})).is_err());
    }
}
