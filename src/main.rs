use serde_json::{Value, json};
use std::env;
use std::fs::OpenOptions;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DEFAULT_PIPE: &str = r"\\.\pipe\joons-mpv";
const DEFAULT_MPV_EXE: &str = r"mpv.exe";
const DEFAULT_RIV_EXE: &str = r"rust-image-viewer.exe";
const RIV_SINGLE_INSTANCE_PIPE: &str = r"\\.\pipe\RustImageViewer_SingleInstance_A7F3B2C1.sock";
const DEFAULT_IPC_EXE: &str = r"joons-mpv.exe";
const DEFAULT_SSH_CONFIG: &str = "/var/lib/j3gateway/.ssh/config";
const CALL_TIMEOUT: Duration = Duration::from_secs(15);

const RIV_SUPPORTED_EXTS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "gif", "psd", "tiff", "tif", "bmp", "ico",
    "mp4", "mkv", "webm", "avi", "mov", "wmv", "flv", "m4v", "3gp", "ogv",
];
const MPV_STATUS_PROPS: &[&str] = &[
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
static SCREENSHOT_SEQ: AtomicU64 = AtomicU64::new(1);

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

fn mpv_exe() -> String {
    env::var("JOONS_MPV_EXE").unwrap_or_else(|_| DEFAULT_MPV_EXE.into())
}

enum PipeError {
    NotFound(String),
    Ipc(String),
}

impl PipeError {
    fn into_message(self) -> String {
        match self {
            PipeError::NotFound(m) | PipeError::Ipc(m) => m,
        }
    }
}

fn pipe_exchange<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    commands: &[Value],
) -> Result<Vec<Value>, String> {
    let mut results = Vec::with_capacity(commands.len());

    for (idx, cmd) in commands.iter().enumerate() {
        let req_id = (idx as i64) + 1;
        let msg = json!({ "command": cmd, "request_id": req_id });
        writeln!(writer, "{msg}").map_err(|e| format!("pipe write failed: {e}"))?;
        writer.flush().map_err(|e| format!("pipe flush failed: {e}"))?;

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

fn pipe_send(pipe: &str, commands: &[Value]) -> Result<Vec<Value>, PipeError> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(pipe)
        .map_err(|e| {
            let msg = format!("mpv IPC pipe not available ({pipe}): {e}");
            if e.kind() == io::ErrorKind::NotFound {
                PipeError::NotFound(msg)
            } else {
                PipeError::Ipc(msg)
            }
        })?;

    let mut reader = BufReader::new(
        file.try_clone()
            .map_err(|e| PipeError::Ipc(format!("pipe clone failed: {e}")))?,
    );
    pipe_exchange(&mut reader, &mut file, commands).map_err(PipeError::Ipc)
}

fn format_mpv_status(
    pipe: &str,
    result: Result<Vec<Value>, PipeError>,
) -> Result<Value, (&'static str, String)> {
    match result {
        Ok(replies) => {
            let mut map = serde_json::Map::new();
            map.insert("running".into(), json!(true));
            map.insert("pipe".into(), json!(pipe));
            for (prop, rep) in MPV_STATUS_PROPS.iter().zip(replies.iter()) {
                let val = if rep["error"].as_str() == Some("success") {
                    rep.get("data").cloned().unwrap_or(Value::Null)
                } else {
                    Value::Null
                };
                map.insert((*prop).into(), val);
            }
            Ok(Value::Object(map))
        }
        Err(PipeError::NotFound(_)) => Ok(json!({ "running": false, "pipe": pipe })),
        Err(PipeError::Ipc(e)) => Err(("MPV_IPC_ERROR", e)),
    }
}

fn mpv_local_status(pipe: &str) -> Result<Value, (&'static str, String)> {
    let cmds: Vec<Value> = MPV_STATUS_PROPS
        .iter()
        .map(|p| json!(["get_property", p]))
        .collect();
    format_mpv_status(pipe, pipe_send(pipe, &cmds))
}

fn resolve_screenshot_path(explicit: Option<&str>) -> String {
    if let Some(p) = explicit {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let pid = std::process::id();
    let seq = SCREENSHOT_SEQ.fetch_add(1, Ordering::Relaxed);
    env::temp_dir()
        .join(format!("joons-mpv-shot-{ts}-{pid}-{seq}.png"))
        .to_string_lossy()
        .into_owned()
}

fn mpv_launch_args(pipe: &str) -> Vec<String> {
    vec![
        "--idle=yes".into(),
        "--keep-open=yes".into(),
        format!("--input-ipc-server={pipe}"),
    ]
}

fn ensure_mpv_running_with<C, L>(
    pipe: &str,
    mut connect: C,
    launch: L,
    timeout: Duration,
    poll_interval: Duration,
) -> Result<bool, String>
where
    C: FnMut(&str) -> io::Result<()>,
    L: FnOnce(&str) -> Result<(), String>,
{
    match connect(pipe) {
        Ok(()) => return Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("failed to connect to mpv IPC pipe ({pipe}): {e}")),
    }
    launch(pipe)?;

    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if connect(pipe).is_ok() {
            return Ok(true);
        }
        std::thread::sleep(poll_interval);
    }
    Err(format!("mpv started but IPC pipe did not appear within 5s ({pipe})"))
}

fn ensure_mpv_running(pipe: &str) -> Result<bool, String> {
    ensure_mpv_running_with(
        pipe,
        |p| OpenOptions::new().read(true).write(true).open(p).map(|_| ()),
        |p| {
            let exe = mpv_exe();
            Command::new(&exe)
                .args(mpv_launch_args(p))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("failed to start mpv ({exe}): {e}"))
        },
        Duration::from_secs(5),
        Duration::from_millis(120),
    )
}

fn open_with<F, S>(
    target: &str,
    mode: &str,
    ensure_running: F,
    send_loadfile: S,
) -> Result<Value, (&'static str, String)>
where
    F: FnOnce() -> Result<bool, String>,
    S: FnOnce(Value) -> Result<Vec<Value>, PipeError>,
{
    let launched = ensure_running().map_err(|e| ("MPV_IPC_ERROR", e))?;
    let rep = send_loadfile(json!(["loadfile", target, mode]))
        .map_err(|e| ("MPV_IPC_ERROR", e.into_message()))?;
    let err = rep
        .first()
        .and_then(|r| r["error"].as_str())
        .unwrap_or("unknown");
    if err != "success" {
        return Err(("MPV_IPC_ERROR", format!("loadfile failed: {err}")));
    }
    Ok(json!({ "opened": true, "launched_new": launched, "target": target, "mode": mode }))
}

fn validate_batch_replies(replies: &[Value]) -> Result<(), (&'static str, String)> {
    for rep in replies {
        match rep.get("error").and_then(Value::as_str) {
            Some("success") => {}
            Some(err) => return Err(("MPV_IPC_ERROR", format!("mpv error: {err}"))),
            None => return Err(("MPV_IPC_ERROR", "mpv reply missing error field".into())),
        }
    }
    Ok(())
}

fn run_local_ipc(req: &Value) -> Result<Value, (&'static str, String)> {
    let pipe = pipe_name();
    let op = req["op"].as_str().unwrap_or("");
    match op {
        "status" => mpv_local_status(&pipe),
        "open" => {
            let target = req["target"]
                .as_str()
                .ok_or(("INVALID_ARGUMENTS", "missing target".into()))?;
            let mode = req["mode"].as_str().unwrap_or("replace");
            open_with(
                target,
                mode,
                || ensure_mpv_running(&pipe),
                |cmd| pipe_send(&pipe, &[cmd]),
            )
        }
        "batch" => {
            let cmds = req["commands"]
                .as_array()
                .ok_or(("INVALID_ARGUMENTS", "missing commands array".into()))?;
            let replies = pipe_send(&pipe, cmds).map_err(|e| ("MPV_IPC_ERROR", e.into_message()))?;
            validate_batch_replies(&replies)?;
            Ok(json!({ "replies": replies }))
        }
        "screenshot" => {
            let mode = req["mode"].as_str().unwrap_or("subtitles");
            let path = resolve_screenshot_path(req.get("path").and_then(Value::as_str));
            let replies = pipe_send(&pipe, &[json!(["screenshot-to-file", path, mode])])
                .map_err(|e| ("MPV_IPC_ERROR", e.into_message()))?;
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
    env::var("JOONS_RIV_EXE").unwrap_or_else(|_| DEFAULT_RIV_EXE.into())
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

fn parse_riv_probe_output(
    output: io::Result<std::process::Output>,
) -> Result<Value, (&'static str, String)> {
    let out = output
        .map_err(|e| ("EXEC_ERROR", format!("failed to run powershell process probe: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let detail = stderr.trim();
        let msg = if detail.is_empty() {
            format!("powershell process probe failed ({})", out.status)
        } else {
            let truncated: String = detail.chars().take(300).collect();
            format!("powershell process probe failed ({}): {truncated}", out.status)
        };
        return Err(("EXEC_ERROR", msg));
    }
    let s = String::from_utf8_lossy(&out.stdout);
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(json!([]));
    }
    let v: Value = serde_json::from_str(trimmed)
        .map_err(|e| ("UPSTREAM_ERROR", format!("invalid JSON from powershell process probe: {e}")))?;
    if v.is_array() {
        Ok(v)
    } else if v.is_object() {
        Ok(json!([v]))
    } else {
        Err((
            "UPSTREAM_ERROR",
            format!("unexpected JSON value from powershell process probe: {trimmed}"),
        ))
    }
}

fn riv_probe_processes() -> Result<Value, (&'static str, String)> {
    let ps = "$p = @(Get-Process -Name 'rust-image-viewer' -ErrorAction SilentlyContinue); if ($p.Count -gt 0) { $p | ForEach-Object { [PSCustomObject]@{ pid=$_.Id; ram_mb=[math]::Round($_.WorkingSet64/1MB,1); title=$_.MainWindowTitle; hwnd=$_.MainWindowHandle.ToInt64() } } | ConvertTo-Json -Compress }";
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-Command", ps]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    parse_riv_probe_output(cmd.output())
}

fn riv_local_status() -> Result<Value, (&'static str, String)> {
    let exe = riv_exe();
    let exe_path = std::path::Path::new(&exe);
    let installed = exe_path.is_file();
    let gstreamer = exe_path
        .parent()
        .map(|d| d.join("gstreamer").is_dir())
        .unwrap_or(false);
    let procs = riv_probe_processes()?;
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
        std::fs::copy(&ini, &bak)
            .map_err(|e| ("IO_ERROR", format!("failed to back up user.ini: {e}")))?;
        std::fs::read_to_string(&ini)
            .map_err(|e| ("IO_ERROR", format!("failed to read user.ini: {e}")))?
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
            let mode = match args.get("mode") {
                None => "replace",
                Some(v) => v.as_str().ok_or((
                    "INVALID_ARGUMENTS",
                    "mode must be a string ('replace' or 'append-play')".into(),
                ))?,
            };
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
            let cmd = match (args.get("position"), args.get("offset")) {
                (Some(pos_val), None) => {
                    let p = pos_val
                        .as_f64()
                        .ok_or(("INVALID_ARGUMENTS", "position must be a number >= 0".into()))?;
                    if p < 0.0 {
                        return Err(("INVALID_ARGUMENTS", "position must be >= 0".into()));
                    }
                    json!(["seek", p, "absolute"])
                }
                (None, Some(off_val)) => {
                    let o = off_val
                        .as_f64()
                        .ok_or(("INVALID_ARGUMENTS", "offset must be a number".into()))?;
                    json!(["seek", o, "relative"])
                }
                _ => return Err(("INVALID_ARGUMENTS", "provide either position (>=0) or offset".into())),
            };
            Ok(json!({ "op": "batch", "commands": [cmd] }))
        }
        "mpv.audio" => {
            let volume = match args.get("volume") {
                None => None,
                Some(val) => {
                    let v = val
                        .as_f64()
                        .ok_or(("INVALID_ARGUMENTS", "volume must be a number (0..=150)".into()))?;
                    if !(0.0..=150.0).contains(&v) {
                        return Err(("INVALID_ARGUMENTS", "volume must be 0..=150".into()));
                    }
                    Some(v)
                }
            };
            let muted = match args.get("muted") {
                None => None,
                Some(val) => Some(
                    val.as_bool()
                        .ok_or(("INVALID_ARGUMENTS", "muted must be a boolean".into()))?,
                ),
            };
            let speed = match args.get("speed") {
                None => None,
                Some(val) => {
                    let s = val
                        .as_f64()
                        .ok_or(("INVALID_ARGUMENTS", "speed must be a number (0.1..=4.0)".into()))?;
                    if !(0.1..=4.0).contains(&s) {
                        return Err(("INVALID_ARGUMENTS", "speed must be 0.1..=4.0".into()));
                    }
                    Some(s)
                }
            };
            let mut cmds = Vec::new();
            if let Some(v) = volume {
                cmds.push(json!(["set_property", "volume", v]));
            }
            if let Some(m) = muted {
                cmds.push(json!(["set_property", "mute", m]));
            }
            if let Some(s) = speed {
                cmds.push(json!(["set_property", "speed", s]));
            }
            if cmds.is_empty() {
                return Err(("INVALID_ARGUMENTS", "provide volume, muted, and/or speed".into()));
            }
            Ok(json!({ "op": "batch", "commands": cmds }))
        }
        "mpv.subtitle" => {
            let visible = match args.get("visible") {
                None => None,
                Some(val) => Some(
                    val.as_bool()
                        .ok_or(("INVALID_ARGUMENTS", "visible must be a boolean".into()))?,
                ),
            };
            let delay = match args.get("delay") {
                None => None,
                Some(val) => Some(
                    val.as_f64()
                        .ok_or(("INVALID_ARGUMENTS", "delay must be a number".into()))?,
                ),
            };
            let track = match args.get("track") {
                None => None,
                Some(val) => {
                    let t = val
                        .as_str()
                        .ok_or(("INVALID_ARGUMENTS", "track must be a string ('auto', 'no', or positive integer)".into()))?;
                    let valid = t == "auto"
                        || t == "no"
                        || (!t.is_empty()
                            && t.chars().all(|c| c.is_ascii_digit())
                            && t.parse::<u64>().is_ok_and(|n| n >= 1));
                    if !valid {
                        return Err((
                            "INVALID_ARGUMENTS",
                            format!("track must be 'auto', 'no', or a positive integer string, got {t:?}"),
                        ));
                    }
                    Some(t)
                }
            };
            let mut cmds = Vec::new();
            if let Some(v) = visible {
                cmds.push(json!(["set_property", "sub-visibility", v]));
            }
            if let Some(d) = delay {
                cmds.push(json!(["set_property", "sub-delay", d]));
            }
            if let Some(t) = track {
                cmds.push(json!(["set_property", "sid", t]));
            }
            if cmds.is_empty() {
                return Err(("INVALID_ARGUMENTS", "provide visible, delay, and/or track".into()));
            }
            Ok(json!({ "op": "batch", "commands": cmds }))
        }
        "mpv.screenshot" => {
            let mode = match args.get("mode") {
                None => "subtitles",
                Some(v) => v.as_str().ok_or((
                    "INVALID_ARGUMENTS",
                    "mode must be subtitles, video, or window".into(),
                ))?,
            };
            if !matches!(mode, "subtitles" | "video" | "window") {
                return Err(("INVALID_ARGUMENTS", "mode must be subtitles, video, or window".into()));
            }
            let path = match args.get("path") {
                None => None,
                Some(v) => {
                    let s = v
                        .as_str()
                        .ok_or(("INVALID_ARGUMENTS", "path must be a string".into()))?
                        .trim();
                    if s.is_empty() {
                        return Err((
                            "INVALID_ARGUMENTS",
                            "path must be a non-empty .png/.jpg/.jpeg/.webp path".into(),
                        ));
                    }
                    let ext = std::path::Path::new(s)
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.to_ascii_lowercase());
                    if !matches!(ext.as_deref(), Some("png" | "jpg" | "jpeg" | "webp")) {
                        return Err((
                            "INVALID_ARGUMENTS",
                            "path extension must be .png, .jpg, .jpeg, or .webp".into(),
                        ));
                    }
                    Some(s)
                }
            };
            Ok(json!({ "op": "screenshot", "mode": mode, "path": path }))
        }
        "mpv.command" => {
            let command = match args.get("command") {
                None => return Err(("INVALID_ARGUMENTS", "non-empty command array is required".into())),
                Some(v) => v
                    .as_array()
                    .filter(|a| !a.is_empty())
                    .ok_or(("INVALID_ARGUMENTS", "command must be a non-empty array".into()))?,
            };
            let first = command[0]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or((
                    "INVALID_ARGUMENTS",
                    "command[0] must be a non-empty string command name".into(),
                ))?;
            let _ = first;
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

fn wait_and_collect_output(
    child: &mut std::process::Child,
    timeout: Duration,
    timeout_msg: &str,
) -> Result<(String, String), (&'static str, String)> {
    let stdout_rx = child.stdout.take().map(|mut out| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.read_to_end(&mut buf);
            let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
        });
        rx
    });
    let stderr_rx = child.stderr.take().map(|mut err| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = err.read_to_end(&mut buf);
            let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
        });
        rx
    });

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(("TIMEOUT", timeout_msg.into()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(("EXEC_ERROR", format!("wait failed: {e}")));
            }
        }
    }

    let collect_deadline =
        Instant::now() + deadline.saturating_duration_since(Instant::now()).min(Duration::from_millis(250));
    let stdout = stdout_rx
        .and_then(|rx| rx.recv_timeout(collect_deadline.saturating_duration_since(Instant::now())).ok())
        .unwrap_or_default();
    let stderr = stderr_rx
        .and_then(|rx| rx.recv_timeout(collect_deadline.saturating_duration_since(Instant::now())).ok())
        .unwrap_or_default();
    Ok((stdout, stderr))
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

    let (stdout, stderr) =
        wait_and_collect_output(&mut child, CALL_TIMEOUT, "mpv ipc call timed out after 15s")?;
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

    parse_remote_ipc_response(trimmed)
}

fn map_remote_error_code(code: Option<&str>) -> &'static str {
    match code {
        Some("PATH_NOT_FOUND") => "PATH_NOT_FOUND",
        Some("INVALID_ARGUMENTS") => "INVALID_ARGUMENTS",
        Some("UNSUPPORTED_FORMAT") => "UNSUPPORTED_FORMAT",
        Some("VIEWER_NOT_INSTALLED") => "VIEWER_NOT_INSTALLED",
        Some("EXEC_ERROR") => "EXEC_ERROR",
        Some("UPSTREAM_ERROR") => "UPSTREAM_ERROR",
        _ => "MPV_IPC_ERROR",
    }
}

fn parse_remote_ipc_response(trimmed: &str) -> Result<Value, (&'static str, String)> {
    let parsed: Value = serde_json::from_str(trimmed)
        .map_err(|e| ("UPSTREAM_ERROR", format!("invalid JSON from mpv bridge: {e}")))?;
    if parsed["ok"].as_bool() == Some(true) {
        Ok(parsed["data"].clone())
    } else {
        let code = map_remote_error_code(parsed["error_code"].as_str());
        let msg = parsed["message"]
            .as_str()
            .unwrap_or("mpv ipc bridge error")
            .to_string();
        Err((code, msg))
    }
}

fn call_tool(params: &Value) -> Result<Value, (&'static str, String)> {
    let name = params["name"]
        .as_str()
        .ok_or(("INVALID_ARGUMENTS", "missing tool name".into()))?;
    let empty_args = Value::Object(serde_json::Map::new());
    let args = params.get("arguments").unwrap_or(&empty_args);
    if !args.is_object() {
        return Err(("INVALID_ARGUMENTS", "arguments must be an object".into()));
    }
    if name.starts_with("mpv.") {
        return Err(("UNKNOWN_TOOL", format!("unknown tool: {name}")));
    }
    let (pc_name, ssh_alias) = resolve_target(args)?;
    let payload = build_ipc_payload(name, args)?;
    let data = invoke_remote_ipc(ssh_alias, &payload)?;
    if name.starts_with("media.") {
        Ok(json!({ "target_pc": pc_name, "executed_on": pc_name, "media": data }))
    } else {
        Ok(json!({ "target_pc": pc_name, "executed_on": pc_name, "mpv": data }))
    }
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
    let empty_params = Value::Object(serde_json::Map::new());
    let params = req.get("params").unwrap_or(&empty_params);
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
            let body = match call_tool(params) {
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
            ("media.status", read_only),
            ("media.open", action.clone()),
            ("media.gallery", action.clone()),
            ("media.control", action),
        ];
        assert_eq!(tools.len(), expected.len());
        for (name, expected_annotations) in expected {
            let tool = tools
                .iter()
                .find(|tool| tool["name"].as_str() == Some(name))
                .unwrap_or_else(|| panic!("missing tool {name}"));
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

    fn fake_output(code: u32, stdout: &str, stderr: &str) -> std::process::Output {
        #[cfg(windows)]
        let status = {
            use std::os::windows::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(code)
        };
        #[cfg(unix)]
        let status = {
            use std::os::unix::process::ExitStatusExt;
            std::process::ExitStatus::from_raw((code as i32) << 8)
        };
        std::process::Output {
            status,
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    #[test]
    fn preserves_known_remote_error_codes_and_falls_back() {
        for code in [
            "PATH_NOT_FOUND",
            "INVALID_ARGUMENTS",
            "UNSUPPORTED_FORMAT",
            "VIEWER_NOT_INSTALLED",
            "EXEC_ERROR",
            "UPSTREAM_ERROR",
        ] {
            let raw = json!({"ok": false, "error_code": code, "message": "boom"}).to_string();
            assert_eq!(parse_remote_ipc_response(&raw).unwrap_err(), (code, "boom".to_string()));
        }
        let unknown = json!({"ok": false, "error_code": "SOME_NEW_CODE", "message": "x"}).to_string();
        assert_eq!(
            parse_remote_ipc_response(&unknown).unwrap_err(),
            ("MPV_IPC_ERROR", "x".to_string())
        );
        let missing = json!({"ok": false, "message": "y"}).to_string();
        assert_eq!(
            parse_remote_ipc_response(&missing).unwrap_err(),
            ("MPV_IPC_ERROR", "y".to_string())
        );
        let ok = json!({"ok": true, "data": {"running": true}}).to_string();
        assert_eq!(parse_remote_ipc_response(&ok).unwrap(), json!({"running": true}));
        assert_eq!(parse_remote_ipc_response("{bad").unwrap_err().0, "UPSTREAM_ERROR");
    }

    #[test]
    fn screenshot_auto_path_is_unique_with_pid_and_preserves_explicit() {
        let p1 = resolve_screenshot_path(None);
        let p2 = resolve_screenshot_path(Some("   "));
        let pid_tag = format!("-{}-", std::process::id());
        assert_ne!(p1, p2);
        assert!(p1.contains(&pid_tag) && p1.ends_with(".png"), "{p1}");
        assert!(p2.contains(&pid_tag) && p2.ends_with(".png"), "{p2}");
        assert_eq!(
            resolve_screenshot_path(Some(r"C:\tmp\custom.png")),
            r"C:\tmp\custom.png"
        );
        assert_eq!(
            resolve_screenshot_path(Some(r"  C:\tmp\custom.png  ")),
            r"C:\tmp\custom.png"
        );
    }

    #[test]
    fn riv_probe_output_distinguishes_empty_from_errors() {
        assert_eq!(parse_riv_probe_output(Ok(fake_output(0, "", ""))).unwrap(), json!([]));
        assert_eq!(
            parse_riv_probe_output(Ok(fake_output(0, r#"{"pid":123}"#, ""))).unwrap(),
            json!([{"pid": 123}])
        );
        assert_eq!(
            parse_riv_probe_output(Ok(fake_output(0, r#"[{"pid":1},{"pid":2}]"#, ""))).unwrap(),
            json!([{"pid": 1}, {"pid": 2}])
        );
        let spawn_err = Err(io::Error::new(io::ErrorKind::NotFound, "powershell missing"));
        assert_eq!(parse_riv_probe_output(spawn_err).unwrap_err().0, "EXEC_ERROR");
        let (exit_code, exit_msg) =
            parse_riv_probe_output(Ok(fake_output(1, "", "access denied"))).unwrap_err();
        assert_eq!(exit_code, "EXEC_ERROR");
        assert!(exit_msg.contains("access denied"), "{exit_msg}");
        assert_eq!(
            parse_riv_probe_output(Ok(fake_output(0, "{bad", ""))).unwrap_err().0,
            "UPSTREAM_ERROR"
        );
        assert_eq!(
            parse_riv_probe_output(Ok(fake_output(0, "42", ""))).unwrap_err().0,
            "UPSTREAM_ERROR"
        );
    }

    #[test]
    fn mpv_status_distinguishes_not_found_from_eof_and_ipc_errors() {
        let pid = std::process::id();
        let seq = SCREENSHOT_SEQ.fetch_add(1, Ordering::Relaxed);
        let missing_path = env::temp_dir()
            .join(format!("joons-mpv-missing-{pid}-{seq}.pipe"))
            .to_string_lossy()
            .into_owned();
        assert_eq!(
            mpv_local_status(&missing_path).unwrap(),
            json!({"running": false, "pipe": missing_path})
        );

        let eof_path = env::temp_dir().join(format!("joons-mpv-eof-{pid}-{seq}.pipe"));
        std::fs::write(&eof_path, b"").unwrap();
        let eof_str = eof_path.to_string_lossy().into_owned();
        let eof_res = mpv_local_status(&eof_str);
        let _ = std::fs::remove_file(&eof_path);
        let (code, msg) = eof_res.unwrap_err();
        assert_eq!(code, "MPV_IPC_ERROR");
        assert!(msg.contains("closed before reply"), "{msg}");

        let replies: Vec<Value> = MPV_STATUS_PROPS
            .iter()
            .map(|p| json!({"error": "success", "data": p}))
            .collect();
        let ok = format_mpv_status("fake-pipe", Ok(replies)).unwrap();
        assert_eq!(ok["running"], json!(true));
        assert_eq!(ok["path"], json!("path"));
        assert_eq!(
            format_mpv_status("fake-pipe", Err(PipeError::Ipc("boom".into()))).unwrap_err(),
            ("MPV_IPC_ERROR", "boom".to_string())
        );
    }

    #[test]
    fn call_tool_and_handle_line_borrow_empty_object_defaults() {
        assert_eq!(call_tool(&json!({})).unwrap_err().0, "INVALID_ARGUMENTS");
        assert_eq!(
            call_tool(&json!({"name": "media.status", "arguments": "bad"})).unwrap_err(),
            ("INVALID_ARGUMENTS", "arguments must be an object".to_string())
        );
        assert_eq!(
            call_tool(&json!({"name": "mpv.seek"})).unwrap_err().0,
            "UNKNOWN_TOOL"
        );
        let resp = handle_line(&catalog(), r#"{"jsonrpc":"2.0","id":1,"method":"tools/call"}"#)
            .unwrap();
        assert_eq!(resp["result"]["isError"], json!(true));
        assert_eq!(
            resp["result"]["structuredContent"]["error_code"],
            json!("INVALID_ARGUMENTS")
        );
    }

    #[test]
    fn mpv_tools_are_removed_from_catalog_while_media_tools_remain() {
        let catalog = catalog();
        let names: Vec<&str> = catalog
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(names, vec!["media.status", "media.open", "media.gallery", "media.control"]);
        assert_eq!(call_tool(&json!({"name": "mpv.status"})).unwrap_err().0, "UNKNOWN_TOOL");
    }

    #[test]
    fn mpv_audio_and_subtitle_reject_partial_invalid_fields() {
        for (tool, args) in [
            ("mpv.audio", json!({"volume": 25, "muted": "false"})),
            ("mpv.audio", json!({"volume": "25", "muted": true})),
            ("mpv.audio", json!({"muted": false, "speed": "1.5"})),
            ("mpv.subtitle", json!({"visible": false, "delay": "1"})),
            ("mpv.subtitle", json!({"visible": "false", "delay": 1.0})),
            ("mpv.subtitle", json!({"delay": 0.5, "track": 1})),
        ] {
            let (code, _) = build_ipc_payload(tool, &args).unwrap_err();
            assert_eq!(code, "INVALID_ARGUMENTS", "{tool} {args}");
        }
        assert_eq!(
            build_ipc_payload("mpv.audio", &json!({"volume": 25, "muted": false, "speed": 1.25}))
                .unwrap(),
            json!({
                "op": "batch",
                "commands": [
                    ["set_property", "volume", 25.0],
                    ["set_property", "mute", false],
                    ["set_property", "speed", 1.25]
                ]
            })
        );
        assert_eq!(
            build_ipc_payload("mpv.subtitle", &json!({"visible": false, "delay": 1.5, "track": "1"}))
                .unwrap(),
            json!({
                "op": "batch",
                "commands": [
                    ["set_property", "sub-visibility", false],
                    ["set_property", "sub-delay", 1.5],
                    ["set_property", "sid", "1"]
                ]
            })
        );
    }

    #[test]
    fn open_with_uses_ipc_loadfile_for_both_cold_and_warm_starts() {
        let args = mpv_launch_args(r"\\.\pipe\test-mpv");
        assert_eq!(
            args,
            vec!["--idle=yes", "--keep-open=yes", r"--input-ipc-server=\\.\pipe\test-mpv"]
        );

        let mut cold_cmds = Vec::new();
        let cold = open_with(
            r"C:\media\clip.mp4",
            "replace",
            || Ok(true),
            |cmd| {
                cold_cmds.push(cmd);
                Ok(vec![json!({"error": "success"})])
            },
        )
        .unwrap();
        assert_eq!(cold_cmds, vec![json!(["loadfile", r"C:\media\clip.mp4", "replace"])]);
        assert_eq!(cold["opened"], json!(true));
        assert_eq!(cold["launched_new"], json!(true));

        let mut warm_cmds = Vec::new();
        let warm = open_with(
            r"C:\media\next.mp4",
            "append-play",
            || Ok(false),
            |cmd| {
                warm_cmds.push(cmd);
                Ok(vec![json!({"error": "success"})])
            },
        )
        .unwrap();
        assert_eq!(warm_cmds, vec![json!(["loadfile", r"C:\media\next.mp4", "append-play"])]);
        assert_eq!(warm["opened"], json!(true));
        assert_eq!(warm["launched_new"], json!(false));

        let (code, msg) = open_with(
            r"C:\media\bad.mp4",
            "replace",
            || Ok(true),
            |_| Ok(vec![json!({"error": "loading failed"})]),
        )
        .unwrap_err();
        assert_eq!(code, "MPV_IPC_ERROR");
        assert!(msg.contains("loading failed"), "{msg}");

        let (code, _) = open_with(
            r"C:\media\empty.mp4",
            "replace",
            || Ok(true),
            |_| Ok(vec![]),
        )
        .unwrap_err();
        assert_eq!(code, "MPV_IPC_ERROR");

        let (code, _) = open_with(
            r"C:\media\ipc.mp4",
            "replace",
            || Ok(true),
            |_| Err(PipeError::Ipc("pipe dropped".into())),
        )
        .unwrap_err();
        assert_eq!(code, "MPV_IPC_ERROR");
    }

    #[test]
    fn ensure_mpv_running_only_launches_on_not_found() {
        let mut launched = false;
        let ok = ensure_mpv_running_with(
            r"\\.\pipe\test",
            |_| Ok(()),
            |_| {
                launched = true;
                Ok(())
            },
            Duration::from_millis(50),
            Duration::from_millis(5),
        )
        .unwrap();
        assert!(!ok);
        assert!(!launched);

        let mut launched = false;
        let err = ensure_mpv_running_with(
            r"\\.\pipe\test",
            |_| Err(io::Error::new(io::ErrorKind::PermissionDenied, "denied")),
            |_| {
                launched = true;
                Ok(())
            },
            Duration::from_millis(50),
            Duration::from_millis(5),
        )
        .unwrap_err();
        assert!(err.contains("denied"), "{err}");
        assert!(!launched);

        let mut attempts = 0;
        let mut launched = false;
        let cold = ensure_mpv_running_with(
            r"\\.\pipe\test",
            |_| {
                attempts += 1;
                if attempts == 1 {
                    Err(io::Error::new(io::ErrorKind::NotFound, "missing"))
                } else {
                    Ok(())
                }
            },
            |_| {
                launched = true;
                Ok(())
            },
            Duration::from_millis(50),
            Duration::from_millis(5),
        )
        .unwrap();
        assert!(cold);
        assert!(launched);
    }

    #[test]
    fn validate_batch_replies_requires_success_error_field() {
        assert!(validate_batch_replies(&[
            json!({"error": "success"}),
            json!({"error": "success", "data": 42}),
        ])
        .is_ok());

        for bad in [
            vec![json!({})],
            vec![json!({"data": 1})],
            vec![json!({"error": null})],
            vec![json!({"error": "property not found"})],
        ] {
            assert_eq!(validate_batch_replies(&bad).unwrap_err().0, "MPV_IPC_ERROR", "{bad:?}");
        }
    }

    #[test]
    fn validates_open_seek_subtitle_and_screenshot_argument_types() {
        for (tool, args) in [
            ("mpv.open", json!({"target": r"C:\a.mp4", "mode": false})),
            ("mpv.open", json!({"target": r"C:\a.mp4", "mode": 1})),
            ("mpv.seek", json!({"position": 10, "offset": "bad"})),
            ("mpv.seek", json!({"position": "bad", "offset": 5})),
            ("mpv.seek", json!({"position": -1})),
            ("mpv.subtitle", json!({"track": "0"})),
            ("mpv.subtitle", json!({"track": "00"})),
            ("mpv.subtitle", json!({"track": "000"})),
            ("mpv.screenshot", json!({"path": 42, "mode": false})),
            ("mpv.screenshot", json!({"mode": false})),
            ("mpv.screenshot", json!({"path": 42})),
            ("mpv.screenshot", json!({"path": ""})),
            ("mpv.screenshot", json!({"path": "   "})),
            ("mpv.screenshot", json!({"path": r"Z:\no-such-2218.txt"})),
        ] {
            assert_eq!(
                build_ipc_payload(tool, &args).unwrap_err().0,
                "INVALID_ARGUMENTS",
                "{tool} {args}"
            );
        }

        assert_eq!(
            build_ipc_payload("mpv.open", &json!({"target": r"C:\a.mp4"})).unwrap()["mode"],
            json!("replace")
        );
        assert_eq!(
            build_ipc_payload("mpv.seek", &json!({"offset": -5})).unwrap(),
            json!({"op": "batch", "commands": [["seek", -5.0, "relative"]]})
        );
        assert_eq!(
            build_ipc_payload("mpv.subtitle", &json!({"track": "01"})).unwrap(),
            json!({"op": "batch", "commands": [["set_property", "sid", "01"]]})
        );
        assert_eq!(
            build_ipc_payload("mpv.screenshot", &json!({})).unwrap(),
            json!({"op": "screenshot", "mode": "subtitles", "path": null})
        );
    }

    #[test]
    fn wait_and_collect_output_drains_large_streams_without_deadlock() {
        #[cfg(windows)]
        let mut child = Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "[Console]::Out.Write('o' * 100000); [Console]::Error.Write('e' * 100000)",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        #[cfg(unix)]
        let mut child = Command::new("sh")
            .args([
                "-c",
                "head -c 100000 /dev/zero | tr '\\0' o; head -c 100000 /dev/zero | tr '\\0' e >&2",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();

        let (stdout, stderr) =
            wait_and_collect_output(&mut child, Duration::from_secs(10), "timed out").unwrap();
        assert_eq!(stdout.len(), 100_000);
        assert_eq!(stderr.len(), 100_000);
    }
}
