#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::{anyhow, Context, Result};
use image::GenericImageView;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use tauri::{Emitter, State, Window};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

struct ProcessState {
    child: Arc<Mutex<Option<Child>>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum SortMode {
    Name,
    Mtime,
    Ctime,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Codec {
    Mpeg4,
    Libx264,
}

#[derive(Debug, Deserialize)]
struct EncodeRequest {
    ffmpeg_path: String,
    input_dir: String,
    output_path: String,
    fps: u32,
    sort: SortMode,
    codec: Codec,
    quality: u32,
}

#[derive(Debug, Serialize, Clone)]
struct ProgressPayload {
    phase: String,
    current: usize,
    total: usize,
    percent: f64,
    message: String,
    eta_seconds: Option<f64>,
    elapsed_seconds: Option<f64>,
}

#[derive(Debug, Serialize)]
struct EncodeResult {
    output_path: String,
    frames: usize,
    width: u32,
    height: u32,
    elapsed_seconds: f64,
}

#[tauri::command]
async fn encode_images_to_mp4(
    window: Window,
    state: State<'_, ProcessState>,
    request: EncodeRequest,
) -> Result<EncodeResult, String> {
    let child_state = state.child.clone();
    tauri::async_runtime::spawn_blocking(move || {
        encode_impl(window, child_state, request).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn cancel_encode(state: State<'_, ProcessState>) -> Result<(), String> {
    let mut guard = state.child.lock().map_err(|_| "process lock poisoned".to_string())?;
    if let Some(child) = guard.as_mut() {
        let _ = child.kill();
    }
    Ok(())
}

#[tauri::command]
async fn open_output_file(path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || open_path_native(PathBuf::from(path)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn open_output_folder(path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || open_path_native(PathBuf::from(path)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn probe_ffmpeg(ffmpeg_path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut cmd = Command::new(&ffmpeg_path);

        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let output = cmd
            .arg("-version")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("ffmpegを起動できません: {} ({})", ffmpeg_path, e))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("ffmpeg -version が失敗しました: {}\n{}", output.status, stderr));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout.lines().next().unwrap_or("ffmpeg version unknown").to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn encode_impl(
    window: Window,
    child_state: Arc<Mutex<Option<Child>>>,
    request: EncodeRequest,
) -> Result<EncodeResult> {
    validate_request(&request)?;

    let input_dir = PathBuf::from(&request.input_dir);
    let output_path = PathBuf::from(&request.output_path);

    emit_progress(&window, "scan", 0, 0, 0.0, "画像ファイルを検索中".to_string(), None, None)?;

    let mut files = collect_images(&input_dir)?;
    if files.is_empty() {
        return Err(anyhow!("画像ファイルが見つかりません"));
    }
    sort_images(&mut files, &request.sort);

    let (width, height) = image::open(&files[0])
        .with_context(|| format!("failed to read first image: {}", files[0].display()))?
        .dimensions();

    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create output directory: {}", parent.display()))?;
        }
    }

    let tmp = tempfile::tempdir()?;
    let list_path = tmp.path().join("frames.txt");
    write_concat_list(&list_path, &files, request.fps)?;

    emit_progress(
        &window,
        "ffmpeg",
        0,
        files.len(),
        0.0,
        "FFmpegを起動中".to_string(),
        None,
        None,
    )?;

    let mut cmd = Command::new(&request.ffmpeg_path);

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    cmd.arg("-hide_banner")
        .arg("-y")
        .arg("-f")
        .arg("concat")
        .arg("-safe")
        .arg("0")
        .arg("-i")
        .arg(&list_path)
        .arg("-vf")
        .arg(format!(
            "scale={}:{}:flags=bicubic,fps={},format=yuv420p",
            even(width),
            even(height),
            request.fps
        ))
        .arg("-an");

    match request.codec {
        Codec::Mpeg4 => {
            cmd.arg("-c:v").arg("mpeg4").arg("-q:v").arg(request.quality.to_string());
        }
        Codec::Libx264 => {
            cmd.arg("-c:v")
                .arg("libx264")
                .arg("-preset")
                .arg("veryfast")
                .arg("-crf")
                .arg(request.quality.to_string());
        }
    }

    cmd.arg("-movflags")
        .arg("+faststart")
        .arg("-progress")
        .arg("pipe:1")
        .arg("-nostats")
        .arg(&output_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().with_context(|| {
        format!(
            "failed to start ffmpeg: {}. PATH上に無い場合はffmpeg.exeを参照で指定してください。",
            request.ffmpeg_path
        )
    })?;

    let stdout = child.stdout.take().ok_or_else(|| anyhow!("failed to capture ffmpeg stdout"))?;
    let stderr = child.stderr.take().ok_or_else(|| anyhow!("failed to capture ffmpeg stderr"))?;

    let stderr_handle = thread::spawn(move || {
        let mut stderr_text = String::new();
        for line in BufReader::new(stderr).lines().map_while(std::result::Result::ok) {
            stderr_text.push_str(&line);
            stderr_text.push('\n');
        }
        stderr_text
    });

    {
        let mut guard = child_state.lock().map_err(|_| anyhow!("process lock poisoned"))?;
        if guard.is_some() {
            let _ = child.kill();
            return Err(anyhow!("別の変換処理が実行中です"));
        }
        *guard = Some(child);
    }

    let total_duration_us = files.len() as f64 * 1_000_000.0 / request.fps as f64;
    let started = Instant::now();
    let mut last_emit = Instant::now() - Duration::from_secs(10);

    for line in BufReader::new(stdout).lines() {
        let line = line.unwrap_or_default();
        if let Some(value) = line.strip_prefix("out_time_ms=") {
            if let Ok(us) = value.trim().parse::<f64>() {
                let percent = (us * 100.0 / total_duration_us).clamp(0.0, 100.0);
                let current = ((us / 1_000_000.0) * request.fps as f64).floor() as usize;
                if last_emit.elapsed() >= Duration::from_millis(200) || percent >= 100.0 {
                    let elapsed = started.elapsed().as_secs_f64();
                    let eta = if percent > 0.5 {
                        Some(elapsed * (100.0 - percent) / percent)
                    } else {
                        None
                    };
                    emit_progress(
                        &window,
                        "ffmpeg",
                        current.min(files.len()),
                        files.len(),
                        percent,
                        "変換中".to_string(),
                        eta,
                        Some(elapsed),
                    )?;
                    last_emit = Instant::now();
                }
            }
        }
    }

    let mut child = {
        let mut guard = child_state.lock().map_err(|_| anyhow!("process lock poisoned"))?;
        guard.take().ok_or_else(|| anyhow!("ffmpeg process was not found"))?
    };

    let status = child.wait()?;
    let stderr_text = stderr_handle
        .join()
        .unwrap_or_else(|_| "failed to join stderr reader thread".to_string());

    if !status.success() {
        return Err(anyhow!("ffmpeg failed with status: {}\n{}", status, stderr_text));
    }

    let elapsed_final = started.elapsed().as_secs_f64();

    emit_progress(
        &window,
        "done",
        files.len(),
        files.len(),
        100.0,
        "完了".to_string(),
        Some(0.0),
        Some(elapsed_final),
    )?;

    Ok(EncodeResult {
        output_path: output_path.to_string_lossy().to_string(),
        frames: files.len(),
        width: even(width),
        height: even(height),
        elapsed_seconds: elapsed_final,
    })
}

fn validate_request(request: &EncodeRequest) -> Result<()> {
    if request.ffmpeg_path.trim().is_empty() {
        return Err(anyhow!("ffmpeg path is empty"));
    }
    if request.fps == 0 || request.fps > 240 {
        return Err(anyhow!("FPSは1〜240で指定してください"));
    }
    if request.quality == 0 || request.quality > 31 {
        return Err(anyhow!("品質は1〜31で指定してください"));
    }
    let input_dir = PathBuf::from(&request.input_dir);
    if !input_dir.is_dir() {
        return Err(anyhow!("入力フォルダが存在しません: {}", input_dir.display()));
    }
    if request.output_path.trim().is_empty() {
        return Err(anyhow!("出力ファイルが指定されていません"));
    }
    Ok(())
}

fn collect_images(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("failed to read {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
            continue;
        };
        let ext = ext.to_ascii_lowercase();
        if matches!(ext.as_str(), "bmp" | "png" | "jpg" | "jpeg") {
            out.push(path);
        }
    }
    Ok(out)
}

fn sort_images(files: &mut [PathBuf], sort: &SortMode) {
    match sort {
        SortMode::Name => files.sort_by(|a, b| file_name(a).cmp(&file_name(b))),
        SortMode::Mtime => files.sort_by(|a, b| system_time_cmp(file_mtime(a), file_mtime(b))),
        SortMode::Ctime => files.sort_by(|a, b| system_time_cmp(file_ctime(a), file_ctime(b))),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

fn file_ctime(path: &Path) -> Option<SystemTime> {
    let meta = fs::metadata(path).ok()?;
    #[cfg(windows)]
    {
        meta.created().ok()
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let secs = meta.ctime();
        let nsecs = meta.ctime_nsec();
        Some(std::time::UNIX_EPOCH + Duration::new(secs as u64, nsecs as u32))
    }
}

fn system_time_cmp(a: Option<SystemTime>, b: Option<SystemTime>) -> Ordering {
    match (a, b) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn write_concat_list(path: &Path, files: &[PathBuf], fps: u32) -> Result<()> {
    let mut f = File::create(path)?;
    let duration = 1.0 / fps as f64;
    for p in files {
        writeln!(f, "file '{}'", concat_escape(p))?;
        writeln!(f, "duration {:.9}", duration)?;
    }
    if let Some(last) = files.last() {
        writeln!(f, "file '{}'", concat_escape(last))?;
    }
    Ok(())
}

fn concat_escape(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").replace('\'', "'\\''")
}

fn even(v: u32) -> u32 {
    if v % 2 == 0 { v } else { v - 1 }
}

fn emit_progress(
    window: &Window,
    phase: &str,
    current: usize,
    total: usize,
    percent: f64,
    message: String,
    eta_seconds: Option<f64>,
    elapsed_seconds: Option<f64>,
) -> Result<()> {
    window.emit(
        "encode-progress",
        ProgressPayload {
            phase: phase.to_string(),
            current,
            total,
            percent,
            message,
            eta_seconds,
            elapsed_seconds,
        },
    )?;
    Ok(())
}

fn open_path_native(path: PathBuf) -> Result<()> {
    if !path.exists() {
        return Err(anyhow!("出力ファイルが存在しません: {}", path.display()));
    }

    #[cfg(windows)]
    {
        let mut cmd = Command::new("cmd");
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.arg("/C")
            .arg("start")
            .arg("")
            .arg(path.as_os_str())
            .spawn()
            .with_context(|| format!("関連付けアプリで開けません: {}", path.display()))?;
    }

    #[cfg(target_os = "linux")]
    {
        Command::new("xdg-open")
            .arg(&path)
            .spawn()
            .with_context(|| format!("xdg-openで開けません: {}", path.display()))?;
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(&path)
            .spawn()
            .with_context(|| format!("openで開けません: {}", path.display()))?;
    }

    Ok(())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(ProcessState { child: Arc::new(Mutex::new(None)) })
        .invoke_handler(tauri::generate_handler![
            encode_images_to_mp4,
            cancel_encode,
            probe_ffmpeg,
            open_output_file,
            open_output_folder
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
