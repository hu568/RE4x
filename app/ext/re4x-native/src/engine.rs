//! `realesrgan-ncnn-vulkan.exe` adapter.
//!
//! The engine always upscales images by a fixed 4x from the model given as its
//! on-disk stem; final scale/dimension is ffmpeg's job in `pipeline`.
//!
//! All calls are serialised through one process-wide mutex that is held for
//! the whole engine process lifetime (single image, directory batch, and the
//! legacy video frame batch), mirroring the legacy Python GPU lock.

use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use crate::paths::Home;
use crate::process;

/// Timeout for one single-image engine invocation (old `upscale` default).
pub const SINGLE_TIMEOUT: Duration = Duration::from_secs(300);
/// Timeout for a plain directory batch (old `upscale_dir` default).
pub const DIR_TIMEOUT: Duration = Duration::from_secs(1800);
/// Timeout for the frame-by-frame batch (old `upscale_dir_with_progress` default).
pub const DIR_PROGRESS_TIMEOUT: Duration = Duration::from_secs(3600);
/// How often the directory batch counts finished output files.
pub const DIR_PROGRESS_INTERVAL: Duration = Duration::from_millis(500);

/// One GPU, one engine process at a time. Held across the entire child
/// lifetime (spawn → wait → progress polling → exit).
static GPU_LOCK: Mutex<()> = Mutex::new(());

fn lock_gpu() -> std::sync::MutexGuard<'static, ()> {
    GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// `-i in -o out -s <scale> -n <model> -f <format>` — the legacy argument order.
fn single_args(input: &Path, output: &Path, model: &str, scale: u32, output_format: &str) -> Vec<String> {
    vec![
        "-i".to_owned(),
        input.to_string_lossy().into_owned(),
        "-o".to_owned(),
        output.to_string_lossy().into_owned(),
        "-s".to_owned(),
        scale.to_string(),
        "-n".to_owned(),
        model.to_owned(),
        "-f".to_owned(),
        output_format.to_owned(),
    ]
}

/// `-i dir -o outdir -s <scale> -n <model> -f <format>` — the legacy order.
fn dir_args(input_dir: &Path, output_dir: &Path, model: &str, scale: u32, output_format: &str) -> Vec<String> {
    vec![
        "-i".to_owned(),
        input_dir.to_string_lossy().into_owned(),
        "-o".to_owned(),
        output_dir.to_string_lossy().into_owned(),
        "-s".to_owned(),
        scale.to_string(),
        "-n".to_owned(),
        model.to_owned(),
        "-f".to_owned(),
        output_format.to_owned(),
    ]
}

fn command_line(program: &Path, args: &[String]) -> String {
    let mut text = program.to_string_lossy().into_owned();
    for arg in args {
        text.push(' ');
        if arg.contains(' ') {
            text.push('"');
            text.push_str(arg);
            text.push('"');
        } else {
            text.push_str(arg);
        }
    }
    text
}

fn engine_failure(out: &process::ProcessOutput, timeout: Duration) -> String {
    if out.timed_out {
        return format!("引擎进程超时（{} 秒），已终止", timeout.as_secs());
    }
    let tail = out.stderr_tail(2000);
    if tail.is_empty() {
        format!("引擎退出码 {}", out.code.unwrap_or(-1))
    } else {
        tail
    }
}

/// Upscale one image by `scale` (normally 4) with the installed `model`.
///
/// `output_format` is the engine's `-f` value (`png` or `jpg`). The output
/// directory is created if needed. Blocking; holds the GPU lock throughout.
pub fn upscale(
    home: &Home,
    input: &Path,
    output: &Path,
    model: &str,
    scale: u32,
    output_format: &str,
) -> Result<(), String> {
    upscale_with_timeout(home, input, output, model, scale, output_format, SINGLE_TIMEOUT)
}

/// `upscale` with an explicit timeout (tests / unusual callers).
pub fn upscale_with_timeout(
    home: &Home,
    input: &Path,
    output: &Path,
    model: &str,
    scale: u32,
    output_format: &str,
    timeout: Duration,
) -> Result<(), String> {
    if !input.is_file() {
        return Err(format!("引擎输入文件不存在：{}", input.display()));
    }
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("无法创建输出目录 {}：{e}", parent.display()))?;
        }
    }
    let args = single_args(input, output, model, scale, output_format);
    let program = home.engine_path();
    let _gpu = lock_gpu();
    let _ = crate::logging::info("sd_enhance.engine", &command_line(&program, &args));
    let out = process::run(&program, &args, Some(&home.root), Some(timeout)).map_err(|e| {
        format!("无法启动引擎 {}：{}", program.display(), e.message)
    })?;
    if out.timed_out || !out.success() {
        let message = engine_failure(&out, timeout);
        let _ = crate::logging::error("sd_enhance.engine", &format!("engine failed: {message}"));
        return Err(message);
    }
    Ok(())
}

/// Upscale every image in `input_dir` into `output_dir` with one engine call.
///
/// Blocking; holds the GPU lock throughout.
pub fn upscale_dir(
    home: &Home,
    input_dir: &Path,
    output_dir: &Path,
    model: &str,
    scale: u32,
    output_format: &str,
    timeout: Duration,
) -> Result<(), String> {
    if !input_dir.is_dir() {
        return Err(format!("引擎输入目录不存在：{}", input_dir.display()));
    }
    fs::create_dir_all(output_dir)
        .map_err(|e| format!("无法创建输出目录 {}：{e}", output_dir.display()))?;
    let args = dir_args(input_dir, output_dir, model, scale, output_format);
    let program = home.engine_path();
    let _gpu = lock_gpu();
    let _ = crate::logging::info("sd_enhance.engine", &command_line(&program, &args));
    let out = process::run(&program, &args, Some(&home.root), Some(timeout)).map_err(|e| {
        format!("无法启动引擎 {}：{}", program.display(), e.message)
    })?;
    if out.timed_out || !out.success() {
        let message = engine_failure(&out, timeout);
        let _ = crate::logging::error("sd_enhance.engine", &format!("engine dir failed: {message}"));
        return Err(message);
    }
    Ok(())
}

/// Number of finished JPEG/PNG files currently in `output_dir` (the legacy
/// progress signal while the engine walks a frame directory).
pub fn count_output_images(output_dir: &Path) -> u32 {
    let mut count = 0u32;
    if let Ok(entries) = fs::read_dir(output_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let is_image = path
                .extension()
                .map(|e| {
                    let e = e.to_string_lossy().to_ascii_lowercase();
                    e == "jpg" || e == "jpeg" || e == "png"
                })
                .unwrap_or(false);
            if is_image {
                count += 1;
            }
        }
    }
    count
}

/// Directory batch with live progress: every `poll_interval` the finished
/// output file count is passed to `on_progress(done, total_frames)`, plus one
/// final call after the engine exits. The GPU lock is held across the whole
/// run including the polling loop, so no other engine can start meanwhile.
pub fn upscale_dir_with_progress<F>(
    home: &Home,
    input_dir: &Path,
    output_dir: &Path,
    model: &str,
    scale: u32,
    output_format: &str,
    total_frames: u32,
    timeout: Duration,
    poll_interval: Duration,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u32, u32),
{
    if !input_dir.is_dir() {
        return Err(format!("引擎输入目录不存在：{}", input_dir.display()));
    }
    fs::create_dir_all(output_dir)
        .map_err(|e| format!("无法创建输出目录 {}：{e}", output_dir.display()))?;
    let args = dir_args(input_dir, output_dir, model, scale, output_format);
    let program = home.engine_path();
    let _gpu = lock_gpu();
    let _ = crate::logging::info("sd_enhance.engine", &command_line(&program, &args));
    let out = process::run_polling(
        &program,
        &args,
        Some(&home.root),
        Some(timeout),
        poll_interval,
        || {
            let done = count_output_images(output_dir);
            on_progress(done, total_frames);
        },
    )
    .map_err(|e| format!("无法启动引擎 {}：{}", program.display(), e.message))?;
    if out.timed_out || !out.success() {
        let message = engine_failure(&out, timeout);
        let _ = crate::logging::error("sd_enhance.engine", &format!("engine batch failed: {message}"));
        return Err(message);
    }
    Ok(())
}

/// Convenience for the legacy video frame batch: always 4x, JPEG output, with
/// the legacy 3600 s timeout and 500 ms poll interval.
pub fn upscale_frames<F>(
    home: &Home,
    frames_dir: &Path,
    out_dir: &Path,
    model: &str,
    total_frames: u32,
    on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u32, u32),
{
    upscale_dir_with_progress(
        home,
        frames_dir,
        out_dir,
        model,
        4,
        "jpg",
        total_frames,
        DIR_PROGRESS_TIMEOUT,
        DIR_PROGRESS_INTERVAL,
        on_progress,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_args_match_the_legacy_order() {
        let args = single_args(
            Path::new(r"C:\in\a.jpg"),
            Path::new(r"C:\out\b.png"),
            "realesrgan-x4plus-anime",
            4,
            "png",
        );
        assert_eq!(
            args,
            vec![
                "-i",
                r"C:\in\a.jpg",
                "-o",
                r"C:\out\b.png",
                "-s",
                "4",
                "-n",
                "realesrgan-x4plus-anime",
                "-f",
                "png"
            ]
        );
    }

    #[test]
    fn dir_args_match_the_legacy_order() {
        let args = dir_args(
            Path::new(r"C:\in"),
            Path::new(r"C:\out"),
            "realesrgan-x4plus-anime",
            4,
            "jpg",
        );
        assert_eq!(
            args,
            vec![
                "-i",
                r"C:\in",
                "-o",
                r"C:\out",
                "-s",
                "4",
                "-n",
                "realesrgan-x4plus-anime",
                "-f",
                "jpg"
            ]
        );
    }
}
