//! ffmpeg / ffprobe adapter: the in-process `realesrgan` filter is the only
//! model-inference path (still images and single-pass video), plus the plain
//! ffmpeg helpers (resize, crop, blend) and media probes.
//!
//! Image upscale: one ffmpeg command runs `realesrgan=model=..:model_path=..`
//! (fixed 4x from the model) followed by an optional `scale=w:h:flags=lanczos`
//! to the requested target. Video upscale: one single-pass ffmpeg command with
//! the same filter. There is no external engine and no frame-by-frame fallback;
//! when the bundled ffmpeg does not register the filter every task fails with
//! an actionable error instead.
//!
//! All arguments are passed as explicit vectors (no shell). ffmpeg runs with
//! its working directory at home.root so the relative model path in the
//! filter graph needs no fragile absolute-path escaping.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime};

use crate::params::{compute_dimension_from_size, round_half_even};
use crate::paths::Home;
use crate::process::{self, ProcessOutput};

/// Timeout for ordinary image operations (resize / crop / blend).
pub const IMAGE_TIMEOUT: Duration = Duration::from_secs(120);
/// Timeout for a probe (ffprobe or ffmpeg -i).
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
/// Timeout for one image filter invocation (realesrgan + lanczos rescale).
pub const UPSCALE_TIMEOUT: Duration = Duration::from_secs(600);
/// Timeout for the single-pass video filter (long videos are slow).
pub const SINGLE_PASS_TIMEOUT: Duration = Duration::from_secs(7200);

// ---------------------------------------------------------------------------
// Process-wide GPU serialisation for model inference
// ---------------------------------------------------------------------------

/// One GPU inference at a time: both still-image upscales and single-pass
/// video upscales hold this mutex for the whole ffmpeg child lifetime (spawn ->
/// wait/stream -> exit, including output cleanup on failure). Probes, resize,
/// crop and blend never take it.
///
/// The old external engine serialised every inference through an identical
/// process-wide lock; filter-only moved all inference into ffmpeg, so the lock
/// lives here and covers every realesrgan filter invocation.
static GPU_LOCK: Mutex<()> = Mutex::new(());

/// Diagnostics for the GPU critical section: currently active, highest
/// concurrency ever observed, total entries. They stay compiled (two atomics
/// per inference) so the real-asset integration tests can observe the real
/// upscale_image / single_pass_video calls without test-only build flags.
static GPU_ACTIVE: AtomicUsize = AtomicUsize::new(0);
static GPU_MAX_ACTIVE: AtomicUsize = AtomicUsize::new(0);
static GPU_TOTAL_ENTERED: AtomicUsize = AtomicUsize::new(0);

/// RAII handle for the single GPU inference slot. Recovers from poisoning so
/// one panicking inference cannot brick every later task. While a guard is
/// alive at most one inference child can exist in this process.
struct GpuSectionGuard {
    _lock: MutexGuard<'static, ()>,
}

impl GpuSectionGuard {
    fn enter() -> Self {
        let lock = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        GPU_TOTAL_ENTERED.fetch_add(1, Ordering::SeqCst);
        let now = GPU_ACTIVE.fetch_add(1, Ordering::SeqCst) + 1;
        GPU_MAX_ACTIVE.fetch_max(now, Ordering::SeqCst);
        Self { _lock: lock }
    }
}

impl Drop for GpuSectionGuard {
    fn drop(&mut self) {
        GPU_ACTIVE.fetch_sub(1, Ordering::SeqCst);
        // The mutex guard field is released after this body returns.
    }
}

/// Snapshot of the GPU inference critical section as
/// (active, max_observed, total_entries). Diagnostic/test hook only.
#[doc(hidden)]
pub fn gpu_inference_diagnostics() -> (usize, usize, usize) {
    (
        GPU_ACTIVE.load(Ordering::SeqCst),
        GPU_MAX_ACTIVE.load(Ordering::SeqCst),
        GPU_TOTAL_ENTERED.load(Ordering::SeqCst),
    )
}

/// Reset the diagnostics counters; only safe while no inference runs (tests
/// hold their own serialisation lock). Diagnostic/test hook only.
#[doc(hidden)]
pub fn reset_gpu_inference_diagnostics() {
    GPU_ACTIVE.store(0, Ordering::SeqCst);
    GPU_MAX_ACTIVE.store(0, Ordering::SeqCst);
    GPU_TOTAL_ENTERED.store(0, Ordering::SeqCst);
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

/// Escape a value for use inside an ffmpeg filtergraph string that is passed
/// as one argv element (no shell). Two levels are required (ffmpeg-filters
/// "Notes on filtergraph escaping"):
///
/// 1. option level: backslash and single quote (the escaping characters)
///    plus colon (the value separator) get a leading backslash;
/// 2. filtergraph level: backslash, single quote and the graph special
///    characters `[`, `]`, `,`, `;` get another leading backslash.
///
/// Backslash and single quote are therefore escaped twice, a colon keeps the
/// option-level escape with its leading backslash doubled, and commas,
/// semicolons and brackets receive one filtergraph-level backslash. Model
/// stems on disk may legally contain characters such as `my,model;x[y]'z`,
/// and after filter-only every image passes through the filter graph, so a
/// partial first-level escape is not enough: an unescaped comma would split
/// the graph, a semicolon would start a new filter chain, brackets would be
/// parsed as labels and an escaped quote would lose one level.
pub fn filter_escape(value: &str) -> String {
    // Level 1: option value (\\ ' :).
    let mut option_level = String::with_capacity(value.len() + 8);
    for ch in value.chars() {
        if matches!(ch, '\\' | '\'' | ':') {
            option_level.push('\\');
        }
        option_level.push(ch);
    }
    // Level 2: the whole filter description (\\ ' [ ] , ;).
    let mut out = String::with_capacity(option_level.len() + 8);
    for ch in option_level.chars() {
        if matches!(ch, '\\' | '\'' | '[' | ']' | ',' | ';') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// The models directory relative to the app root with forward slashes, e.g.
/// tools/models. ffmpeg child runs with cwd = home.root; forward slashes
/// only because filtergraph parsing eats single backslashes. Falls back to an
/// absolute forward-slash path when the models directory is not under root.
pub fn model_path_relative(home: &Home) -> String {
    let models = home.models_dir();
    let path = models
        .strip_prefix(&home.root)
        .map(Path::to_path_buf)
        .unwrap_or(models);
    path.to_string_lossy().replace('\\', "/")
}

/// Build the realesrgan=model=..:model_path=.. filtergraph fragment shared by
/// still images and video. The model is the on-disk stem of the .param/.bin
/// pair; the path is relative to ffmpeg's cwd (the app root) with forward
/// slashes, and both values are filtergraph-escaped.
pub fn realesrgan_filter(model: &str, model_path: &str) -> String {
    format!(
        "realesrgan=model={}:model_path={}",
        filter_escape(model),
        filter_escape(model_path)
    )
}

/// Actionable user-facing message when the bundled ffmpeg does not register
/// the in-process realesrgan filter. The filter is the only model-inference
/// path, so every upscale task refuses to run and points at the fix.
pub fn missing_filter_message() -> String {
    "当前 ffmpeg 缺少内置的 realesrgan 放大滤镜，无法执行图片或视频放大。请使用 RE4x 发行包自带的 ffmpeg（内置 realesrgan 滤镜），或重新下载完整发行包后再试。"
        .to_owned()
}

/// Require a usable ffmpeg that registers the realesrgan filter. Called at the
/// entry of every upscale task (and again before each filter invocation) so a
/// mismatched ffmpeg fails fast with an actionable Chinese error instead of
/// silently falling back to some other inference path.
pub fn require_realesrgan_filter(home: &Home) -> Result<(), String> {
    let ffmpeg = home.ffmpeg_path();
    if !ffmpeg.is_file() {
        let message = format!(
            "缺少 ffmpeg（tools/{}）：图片缩放、滤镜放大与视频处理都依赖它。请重新下载完整发行包，或把 ffmpeg 放回 tools 目录后重试。",
            crate::paths::FFMPEG_EXE_NAME
        );
        let _ = crate::logging::error("sd_enhance.ffmpeg", &message);
        return Err(message);
    }
    if !detect_realesrgan_filter(home) {
        let message = missing_filter_message();
        let _ = crate::logging::error("sd_enhance.ffmpeg", &message);
        return Err(message);
    }
    Ok(())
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

fn ensure_parent(output: &Path) -> Result<(), String> {
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("无法创建输出目录 {}：{e}", parent.display()))?;
        }
    }
    Ok(())
}

/// Failure text for a finished ffmpeg/ffprobe child: timeout notice, else the
/// stderr tail (the legacy _ffmpeg_error keeps the tail, limit 500), else
/// the exit code.
fn failure_tail(out: &ProcessOutput, timeout: Duration, limit: usize) -> String {
    if out.timed_out {
        return format!("处理超时（{} 秒），已终止", timeout.as_secs());
    }
    let tail = out.stderr_tail(limit);
    if tail.is_empty() {
        format!("ffmpeg 退出码 {}", out.code.unwrap_or(-1))
    } else {
        tail
    }
}

fn run_ffmpeg_checked(
    home: &Home,
    args: &[String],
    timeout: Duration,
    what: &str,
    limit: usize,
) -> Result<ProcessOutput, String> {
    let ffmpeg = home.ffmpeg_path();
    let _ = crate::logging::info("sd_enhance.ffmpeg", &command_line(&ffmpeg, args));
    let out = process::run(&ffmpeg, args, Some(&home.root), Some(timeout))
        .map_err(|e| format!("无法启动 ffmpeg（{}）：{e}", ffmpeg.display()))?;
    if out.timed_out || !out.success() {
        let message = format!("{what}失败：{}", failure_tail(&out, timeout, limit));
        let _ = crate::logging::error("sd_enhance.ffmpeg", &message);
        return Err(message);
    }
    Ok(out)
}

fn as_args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn path_arg(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

// ---------------------------------------------------------------------------
// Image dimensions (header reads; no decoding, no Pillow)
// ---------------------------------------------------------------------------

/// Read the pixel dimensions of an image from its header (PNG, JPEG, GIF,
/// BMP, WebP, classic TIFF). Only the header bytes are examined; pixel data
/// is never decoded, so multi-hundred-megapixel sources are fine. TIFF is an
/// accepted input extension (.tiff/.TIFF), so its first IFD must be readable
/// here; BigTIFF (magic 43) is not accepted.
pub fn image_dimensions(path: &Path) -> Result<(u32, u32), String> {
    let data = fs::read(path).map_err(|e| format!("Failed to read input dimensions: {e}"))?;
    detect_image_dimensions(&data)
        .ok_or_else(|| format!("Failed to read input dimensions from {}", path.display()))
}

#[allow(dead_code)]
fn detect_image_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() >= 24 && data.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        let w = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
        let h = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
        if w > 0 && h > 0 {
            return Some((w, h));
        }
        return None;
    }
    if data.len() >= 4 && data[0] == 0xFF && data[1] == 0xD8 {
        return jpeg_dimensions(data);
    }
    if data.len() >= 10 && (data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")) {
        let w = u16::from_le_bytes([data[6], data[7]]) as u32;
        let h = u16::from_le_bytes([data[8], data[9]]) as u32;
        if w > 0 && h > 0 {
            return Some((w, h));
        }
        return None;
    }
    if data.len() >= 26 && data.starts_with(b"BM") {
        let dib = u32::from_le_bytes([data[14], data[15], data[16], data[17]]) as usize;
        if dib == 12 {
            let w = u16::from_le_bytes([data[18], data[19]]) as u32;
            let h = u16::from_le_bytes([data[20], data[21]]) as u32;
            if w > 0 && h > 0 {
                return Some((w, h));
            }
        } else if dib >= 40 {
            let w = i32::from_le_bytes([data[18], data[19], data[20], data[21]]);
            let h = i32::from_le_bytes([data[22], data[23], data[24], data[25]]);
            if w > 0 && h != 0 {
                return Some((w as u32, h.unsigned_abs()));
            }
        }
        return None;
    }
    if data.len() >= 30 && data.starts_with(b"RIFF") && &data[8..12] == b"WEBP" {
        return webp_dimensions(data);
    }
    if data.len() >= 8 && (data.starts_with(b"II*\0") || data.starts_with(b"MM\0*")) {
        return tiff_dimensions(data);
    }
    None
}

/// Read ImageWidth (tag 256) and ImageLength (tag 257) from the first IFD of a
/// classic TIFF (`II*\0` little-endian or `MM\0*` big-endian, magic 42).
///
/// Every offset/length is bounds-checked with checked arithmetic before it is
/// used; a truncated header, an out-of-range IFD offset, an impossible entry
/// count, missing tags, zero dimensions or BigTIFF (magic 43) all return None
/// instead of panicking. The dimension values may be stored as SHORT or LONG
/// (some writers also use BYTE), count 1; multi-page TIFFs are measured from
/// their first IFD, matching what ffmpeg decodes with `-frames:v 1`.
fn tiff_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 8 {
        return None;
    }
    let little = match &data[0..4] {
        b"II*\0" => true,
        b"MM\0*" => false,
        // Includes BigTIFF ("II+\0" / "MM\0+", magic 43), which is rejected.
        _ => return None,
    };
    let read_u16 = |off: usize| -> Option<u16> {
        let end = off.checked_add(2)?;
        let bytes = data.get(off..end)?;
        Some(if little {
            u16::from_le_bytes([bytes[0], bytes[1]])
        } else {
            u16::from_be_bytes([bytes[0], bytes[1]])
        })
    };
    let read_u32 = |off: usize| -> Option<u32> {
        let end = off.checked_add(4)?;
        let bytes = data.get(off..end)?;
        Some(if little {
            u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        } else {
            u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        })
    };

    let ifd_offset = read_u32(4)? as usize;
    if ifd_offset < 8 || ifd_offset > data.len() {
        return None;
    }
    let entry_count = read_u16(ifd_offset)? as usize;
    let entries_start = ifd_offset.checked_add(2)?;
    let entries_end = entries_start.checked_add(entry_count.checked_mul(12)?)?;
    if entries_end > data.len() {
        return None; // truncated directory
    }

    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    for index in 0..entry_count {
        let entry = entries_start.checked_add(index.checked_mul(12)?)?;
        let tag = read_u16(entry)?;
        if tag != 256 && tag != 257 {
            continue;
        }
        let field_type = read_u16(entry.checked_add(2)?)?;
        let count = read_u32(entry.checked_add(4)?)?;
        if count != 1 {
            continue;
        }
        // Value or offset lives in the last 4 bytes of the entry. For count 1
        // the value is stored inline: BYTE in the first byte, SHORT in the
        // first two bytes (in file byte order), LONG in all four bytes.
        let value = match field_type {
            1 => *data.get(entry.checked_add(8)?)? as u32,
            3 => read_u16(entry.checked_add(8)?)? as u32,
            4 => read_u32(entry.checked_add(8)?)?,
            _ => continue,
        };
        if value == 0 {
            continue;
        }
        if tag == 256 {
            width = Some(value);
        } else {
            height = Some(value);
        }
    }
    match (width, height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some((w, h)),
        _ => None,
    }
}

fn jpeg_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2usize;
    while i + 1 < data.len() {
        if data[i] != 0xFF {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < data.len() && data[j] == 0xFF {
            j += 1;
        }
        if j >= data.len() {
            break;
        }
        let marker = data[j];
        i = j + 1;
        if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if i + 2 > data.len() {
            break;
        }
        let len = u16::from_be_bytes([data[i], data[i + 1]]) as usize;
        if len < 2 || i + len > data.len() {
            break;
        }
        let is_sof =
            (0xC0..=0xCF).contains(&marker) && marker != 0xC4 && marker != 0xC8 && marker != 0xCC;
        if is_sof && len >= 7 {
            let h = u16::from_be_bytes([data[i + 3], data[i + 4]]) as u32;
            let w = u16::from_be_bytes([data[i + 5], data[i + 6]]) as u32;
            if w > 0 && h > 0 {
                return Some((w, h));
            }
            return None;
        }
        i += len;
    }
    None
}

fn webp_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    let chunk = &data[12..16];
    if chunk == b"VP8 " {
        if data.len() >= 30 && data[23] == 0x9D && data[24] == 0x01 && data[25] == 0x2A {
            let w = (u16::from_le_bytes([data[26], data[27]]) & 0x3FFF) as u32;
            let h = (u16::from_le_bytes([data[28], data[29]]) & 0x3FFF) as u32;
            if w > 0 && h > 0 {
                return Some((w, h));
            }
        }
    } else if chunk == b"VP8L" {
        if data.len() >= 25 && data[20] == 0x2F {
            let b = u32::from_le_bytes([data[21], data[22], data[23], data[24]]);
            let w = (b & 0x3FFF) + 1;
            let h = ((b >> 14) & 0x3FFF) + 1;
            return Some((w, h));
        }
    } else if chunk == b"VP8X" {
        if data.len() >= 30 {
            let w = (data[24] as u32 | (data[25] as u32) << 8 | (data[26] as u32) << 16) + 1;
            let h = (data[27] as u32 | (data[28] as u32) << 8 | (data[29] as u32) << 16) + 1;
            return Some((w, h));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Image operations (ffmpeg scale / crop / blend)
// ---------------------------------------------------------------------------

/// Resize to exact dimensions with lanczos:
/// ffmpeg -i in -vf scale=w:h:flags=lanczos -y out.
pub fn resize(
    home: &Home,
    input: &Path,
    output: &Path,
    width: u32,
    height: u32,
) -> Result<(), String> {
    if !input.is_file() {
        return Err(format!("Input file not found: {}", input.display()));
    }
    ensure_parent(output)?;
    let args = vec![
        "-i".to_owned(),
        path_arg(input),
        "-vf".to_owned(),
        format!("scale={width}:{height}:flags=lanczos"),
        "-y".to_owned(),
        path_arg(output),
    ];
    run_ffmpeg_checked(home, &args, IMAGE_TIMEOUT, "缩放", 500).map(|_| ())
}

/// Center-crop to exact dimensions: ffmpeg -i in -vf crop=w:h -y out.
pub fn crop(
    home: &Home,
    input: &Path,
    output: &Path,
    width: u32,
    height: u32,
) -> Result<(), String> {
    if !input.is_file() {
        return Err(format!("Input file not found: {}", input.display()));
    }
    ensure_parent(output)?;
    let args = vec![
        "-i".to_owned(),
        path_arg(input),
        "-vf".to_owned(),
        format!("crop={width}:{height}"),
        "-y".to_owned(),
        path_arg(output),
    ];
    run_ffmpeg_checked(home, &args, IMAGE_TIMEOUT, "裁剪", 500).map(|_| ())
}

/// Resize by a multiplicative scale factor: read the input dimensions from
/// the header, compute max(1, round(w * scale)) (Python round: ties to
/// even) and delegate to resize.
pub fn resize_by_scale(home: &Home, input: &Path, output: &Path, scale: f64) -> Result<(), String> {
    if !input.is_file() {
        return Err(format!("Input file not found: {}", input.display()));
    }
    let (w, h) = image_dimensions(input)?;
    let target_w = scaled_dimension(w, scale);
    let target_h = scaled_dimension(h, scale);
    resize(home, input, output, target_w, target_h)
}

fn scaled_dimension(value: u32, scale: f64) -> u32 {
    let raw = round_half_even(value as f64 * scale);
    if !raw.is_finite() || raw < 1.0 {
        return 1;
    }
    if raw > u32::MAX as f64 {
        return u32::MAX;
    }
    raw as u32
}

/// Target dimensions of one model pass: the model always produces a 4x frame
/// and the ffmpeg lanczos rescale takes it to target_scale of the source.
/// Kept as round_half_even(4w * (target_scale / 4)) — the same arithmetic as
/// the old engine-PNG + resize_by_scale pair — so target-size parity (including
/// ties-to-even boundaries) is preserved.
pub fn model_output_dimensions(src_w: u32, src_h: u32, target_scale: f64) -> (u32, u32) {
    let factor = target_scale / 4.0;
    (
        scaled_dimension(src_w.saturating_mul(4), factor),
        scaled_dimension(src_h.saturating_mul(4), factor),
    )
}

/// Upscale one still image with the in-process realesrgan filter in a single
/// ffmpeg command: realesrgan=model=..:model_path=.. (fixed 4x) followed by a
/// scale=w:h:flags=lanczos down/up to target_scale of the source.
///
/// This is the only image upscale path. The model is validated by the
/// caller's params; the output container is chosen by the output extension
/// (png/jpg). If the requested target is exactly the model's 4x output the
/// scale filter is omitted. The output is removed on failure.
pub fn upscale_image(
    home: &Home,
    input: &Path,
    output: &Path,
    model: &str,
    target_scale: f64,
) -> Result<(), String> {
    if !input.is_file() {
        return Err(format!("Input file not found: {}", input.display()));
    }
    ensure_parent(output)?;
    require_realesrgan_filter(home)?;

    // One GPU inference at a time: hold the process-wide slot for the whole
    // ffmpeg child lifetime and the failure cleanup below.
    let _gpu = GpuSectionGuard::enter();
    let (src_w, src_h) = image_dimensions(input)?;
    let (target_w, target_h) = model_output_dimensions(src_w, src_h, target_scale);
    let model_w = src_w.saturating_mul(4);
    let model_h = src_h.saturating_mul(4);
    let model_path = model_path_relative(home);
    let sr = realesrgan_filter(model, &model_path);
    let chain = if target_w == model_w && target_h == model_h {
        sr
    } else {
        format!("{sr},scale={target_w}:{target_h}:flags=lanczos")
    };

    let args = vec![
        "-hide_banner".to_owned(),
        "-i".to_owned(),
        path_arg(input),
        "-vf".to_owned(),
        chain,
        "-frames:v".to_owned(),
        "1".to_owned(),
        "-y".to_owned(),
        path_arg(output),
    ];
    let result = run_ffmpeg_checked(home, &args, UPSCALE_TIMEOUT, "图片放大", 500).map(|_| ());
    if result.is_err() && output.is_file() {
        let _ = fs::remove_file(output);
    }
    result
}

/// True when both paths have the same (case-insensitive) extension. Only then
/// can a pass-through blend result be a raw byte copy.
fn same_image_extension(a: &Path, b: &Path) -> bool {
    match (a.extension(), b.extension()) {
        (Some(x), Some(y)) => x
            .to_string_lossy()
            .eq_ignore_ascii_case(&y.to_string_lossy()),
        _ => false,
    }
}

/// Pass one blend input through as the output. Same extension: byte-for-byte
/// copy (existing pass-through semantics). Different extension: ffmpeg
/// re-encodes the staged image into the requested output container. This is
/// what makes a dual-model blend at mix_ratio 1.0 with a .jpg result a real
/// JPEG instead of PNG bytes behind a .jpg name (staged files are always
/// stg*_<hex>.png).
fn passthrough_blend_input(home: &Home, source: &Path, output: &Path) -> Result<(), String> {
    if same_image_extension(source, output) {
        fs::copy(source, output).map_err(|e| format!("复制混合输入失败：{e}"))?;
        return Ok(());
    }
    let args = vec![
        "-hide_banner".to_owned(),
        "-i".to_owned(),
        path_arg(source),
        "-frames:v".to_owned(),
        "1".to_owned(),
        "-y".to_owned(),
        path_arg(output),
    ];
    run_ffmpeg_checked(home, &args, IMAGE_TIMEOUT, "混合输出转码", 500).map(|_| ())
}

/// Blend two images with ffmpeg's overlay blend filter
/// (all_mode=overlay:all_opacity=<ratio>). ratio <= 0 passes A through and
/// ratio >= 1 passes B through: a byte-for-byte copy when source and output
/// share the extension, otherwise ffmpeg re-encodes into the requested
/// container (e.g. staged PNG -> .jpg at ratio 1.0 must yield real JPEG
/// bytes). Both inputs are validated first. Different dimensions scale B to
/// A's size with aspect-preserving padding, then blend.
pub fn blend(home: &Home, a: &Path, b: &Path, output: &Path, ratio: f64) -> Result<(), String> {
    if !a.is_file() {
        return Err(format!("Input A not found: {}", a.display()));
    }
    if !b.is_file() {
        return Err(format!("Input B not found: {}", b.display()));
    }
    ensure_parent(output)?;

    // Ratio extremes pass one input through unchanged. Same extension: raw
    // copy; different extension (staged .png -> .jpg): re-encode via ffmpeg.
    if ratio <= 0.0 {
        return passthrough_blend_input(home, a, output);
    }
    if ratio >= 1.0 {
        return passthrough_blend_input(home, b, output);
    }

    let (w_a, h_a) = image_dimensions(a)?;
    let (w_b, h_b) = image_dimensions(b)?;
    let opacity = format!("{}", ratio.clamp(0.0, 1.0));

    let filter_complex = if (w_a, h_a) == (w_b, h_b) {
        format!("[0:v][1:v]blend=all_mode=overlay:all_opacity={opacity}")
    } else {
        format!(
            "[1:v]scale={w_a}:{h_a}:force_original_aspect_ratio=decrease,pad={w_a}:{h_a}:(ow-iw)/2:(oh-ih)/2[1s];[0:v][1s]blend=all_mode=overlay:all_opacity={opacity}"
        )
    };

    let args = vec![
        "-i".to_owned(),
        path_arg(a),
        "-i".to_owned(),
        path_arg(b),
        "-filter_complex".to_owned(),
        filter_complex,
        "-y".to_owned(),
        path_arg(output),
    ];
    run_ffmpeg_checked(home, &args, IMAGE_TIMEOUT, "混合", 500).map(|_| ())
}

// ---------------------------------------------------------------------------
// Feature detection + video probing
// ---------------------------------------------------------------------------

/// Cached positive probe result tied to the exact ffmpeg file (size + mtime).
/// Negative results are never stored.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FilterProbeCacheEntry {
    len: u64,
    modified: Option<SystemTime>,
    available: bool,
}

fn filter_cache() -> &'static Mutex<HashMap<PathBuf, FilterProbeCacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, FilterProbeCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Identity of the ffmpeg file at a path: byte length and last-modified time.
/// Replacing or rewriting the file changes at least one of them, which
/// invalidates a cached positive probe.
fn ffmpeg_fingerprint(ffmpeg: &Path) -> Option<(u64, Option<SystemTime>)> {
    let metadata = fs::metadata(ffmpeg).ok()?;
    if !metadata.is_file() {
        return None;
    }
    Some((metadata.len(), metadata.modified().ok()))
}

/// True when ffmpeg's "-filters" listing registers a filter named exactly
/// realesrgan. Pure parser so it can be unit-tested without spawning ffmpeg.
/// Listing lines look like " .. realesrgan        V->V       Real-ESRGAN ...",
/// so the filter name is the second whitespace-separated token.
pub fn filter_list_has_realesrgan(stdout: &str) -> bool {
    stdout.lines().any(|line| {
        let mut parts = line.split_whitespace();
        matches!((parts.next(), parts.next()), (Some(_), Some("realesrgan")))
    })
}

/// Uncached probe: run ffmpeg -hide_banner -filters and return true when a
/// line registers the in-process realesrgan filter. Any spawn error,
/// non-zero exit or timeout means "not available".
pub fn probe_realesrgan_filter(ffmpeg: &Path) -> bool {
    let args = as_args(&["-hide_banner", "-filters"]);
    let Ok(out) = process::run(ffmpeg, &args, None, Some(PROBE_TIMEOUT)) else {
        return false;
    };
    if out.timed_out || !out.success() {
        return false;
    }
    filter_list_has_realesrgan(&out.stdout)
}

/// Cached detection of the in-process realesrgan ffmpeg filter (the custom
/// filter-only build). A positive result is cached per path together with the
/// file's (len, mtime) and is reused only while both still match, so replacing
/// ffmpeg in place (including swapping the right build back in at the same
/// path) always re-probes. A negative result is never cached: the next call
/// probes again immediately, so a fixed ffmpeg works without restarting.
pub fn detect_realesrgan_filter(home: &Home) -> bool {
    detect_realesrgan_filter_at(&home.ffmpeg_path())
}

pub fn detect_realesrgan_filter_at(ffmpeg: &Path) -> bool {
    let key = ffmpeg.to_path_buf();
    let before = ffmpeg_fingerprint(&key);
    if let Some((len, modified)) = before {
        let cached = filter_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .and_then(|entry| {
                (entry.len == len && entry.modified == modified).then_some(entry.available)
            });
        if let Some(available) = cached {
            return available;
        }
    }

    let available = probe_realesrgan_filter(&key);
    let after = ffmpeg_fingerprint(&key);
    {
        let mut cache = filter_cache().lock().unwrap_or_else(|e| e.into_inner());
        if available {
            // Cache a success only if the file did not change while probing.
            if let (Some((len_before, m_before)), Some((len_after, m_after))) = (before, after) {
                if len_before == len_after && m_before == m_after {
                    cache.insert(
                        key.clone(),
                        FilterProbeCacheEntry {
                            len: len_after,
                            modified: m_after,
                            available: true,
                        },
                    );
                }
            }
        } else {
            // Never cache a negative probe: a transient spawn/lock/timeout
            // failure or a wrong ffmpeg must be retried on the next call.
            cache.remove(&key);
        }
    }
    let _ = crate::logging::info(
        "sd_enhance.ffmpeg",
        if available {
            "ffmpeg realesrgan filter: available (filter-only pipeline)"
        } else {
            "ffmpeg realesrgan filter: NOT available (filter-only pipeline cannot run)"
        },
    );
    available
}

/// Clear the cached realesrgan filter probe (tests).
pub fn clear_filter_cache() {
    filter_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

/// What probe_video_info learned about a video: unknown fields stay None;
/// fps falls back to 24.0).
#[derive(Clone, Debug, PartialEq)]
pub struct VideoInfo {
    pub fps: f64,
    pub duration: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl Default for VideoInfo {
    fn default() -> Self {
        Self {
            fps: 24.0,
            duration: None,
            width: None,
            height: None,
        }
    }
}

fn round_fps(fps: f64) -> f64 {
    round_half_even(fps * 100.0) / 100.0
}

fn parse_ffprobe_json(text: &str) -> Option<VideoInfo> {
    let data: serde_json::Value = serde_json::from_str(text).ok()?;
    let mut info = VideoInfo::default();
    if let Some(streams) = data.get("streams").and_then(serde_json::Value::as_array) {
        for stream in streams {
            if stream.get("codec_type").and_then(serde_json::Value::as_str) != Some("video") {
                continue;
            }
            for key in ["avg_frame_rate", "r_frame_rate"] {
                let fps_str = stream
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                if let Some((num, den)) = fps_str.split_once('/') {
                    if let (Ok(num), Ok(den)) =
                        (num.trim().parse::<f64>(), den.trim().parse::<f64>())
                    {
                        if den != 0.0 {
                            let fps = num / den;
                            if fps > 0.0 {
                                info.fps = round_fps(fps);
                                break;
                            }
                        }
                    }
                }
            }
            info.width = stream
                .get("width")
                .and_then(serde_json::Value::as_u64)
                .map(|v| v as u32);
            info.height = stream
                .get("height")
                .and_then(serde_json::Value::as_u64)
                .map(|v| v as u32);
            break;
        }
    }
    if let Some(duration) = data
        .get("format")
        .and_then(|f| f.get("duration"))
        .and_then(|d| {
            d.as_f64()
                .or_else(|| d.as_str().and_then(|s| s.parse::<f64>().ok()))
        })
    {
        info.duration = Some(duration);
    }
    Some(info)
}

/// Parse the Duration line, frame-rate and dimension lines out of
/// ffmpeg -i stderr. Pure function so it can be unit-tested without spawns.
pub fn parse_ffmpeg_probe_output(text: &str) -> VideoInfo {
    let mut info = VideoInfo::default();

    if let Some(idx) = text.find("Duration:") {
        let rest = text[idx + "Duration:".len()..].trim_start();
        let token: String = rest
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != ',')
            .collect();
        let pieces: Vec<&str> = token.split(':').collect();
        if pieces.len() == 3 {
            if let (Ok(h), Ok(m), Ok(s)) = (
                pieces[0].parse::<u32>(),
                pieces[1].parse::<u32>(),
                pieces[2].parse::<f64>(),
            ) {
                info.duration = Some(h as f64 * 3600.0 + m as f64 * 60.0 + s);
            }
        }
    }

    if let Some(idx) = text.find("Video:") {
        let section = &text[idx + "Video:".len()..];
        if let Some(fps) =
            number_before_word(section, "fps").or_else(|| number_before_word(section, "tbr"))
        {
            if fps > 0.0 {
                info.fps = round_fps(fps);
            }
        }
        if let Some((w, h)) = find_dimensions(section) {
            info.width = Some(w);
            info.height = Some(h);
        }
    }

    info
}

/// Legacy regex Video:.*?(\d+\.?\d*)\s*fps: the number directly before a
/// standalone word occurrence.
fn number_before_word(section: &str, word: &str) -> Option<f64> {
    let mut from = 0usize;
    while let Some(rel) = section[from..].find(word) {
        let pos = from + rel;
        let end = pos + word.len();
        let before_ok = section[..pos]
            .chars()
            .next_back()
            .map_or(true, |c| !c.is_alphanumeric());
        let after_ok = section[end..]
            .chars()
            .next()
            .map_or(true, |c| !c.is_alphanumeric());
        if before_ok && after_ok {
            let trimmed = section[..pos].trim_end();
            let digits: String = trimmed
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect::<Vec<char>>()
                .into_iter()
                .rev()
                .collect();
            if let Ok(value) = digits.parse::<f64>() {
                if value > 0.0 {
                    return Some(value);
                }
            }
        }
        from = end;
    }
    None
}

/// Legacy regex \b(\d{2,5})x(\d{2,5})\b over the Video: section.
fn find_dimensions(section: &str) -> Option<(u32, u32)> {
    let bytes = section.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        if i > 0 && bytes[i - 1].is_ascii_digit() {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        let run1 = j - i;
        if (2..=5).contains(&run1) && j < bytes.len() && bytes[j] == b'x' {
            let mut k = j + 1;
            while k < bytes.len() && bytes[k].is_ascii_digit() {
                k += 1;
            }
            let run2 = k - (j + 1);
            if (2..=5).contains(&run2) {
                let w: u32 = section[i..j].parse().ok()?;
                let h: u32 = section[j + 1..k].parse().ok()?;
                if w > 0 && h > 0 {
                    return Some((w, h));
                }
            }
        }
        i = j;
    }
    None
}

/// Probe fps / duration / width / height of video.
///
/// Prefers ffprobe -print_format json -show_streams -show_format when an
/// ffprobe binary exists; the bundled whitelist ffmpeg ships none, so the
/// fallback parses ffmpeg -i stderr. Unknown fields stay None; fps falls
/// back to 24.0. Never fails (returns defaults when nothing is readable).
pub fn probe_video_info(home: &Home, video: &Path) -> VideoInfo {
    if !video.is_file() {
        return VideoInfo::default();
    }
    let ffprobe = home.ffprobe_path();
    if ffprobe.is_file() {
        let args = vec![
            "-v".to_owned(),
            "quiet".to_owned(),
            "-print_format".to_owned(),
            "json".to_owned(),
            "-show_streams".to_owned(),
            "-show_format".to_owned(),
            path_arg(video),
        ];
        if let Ok(out) = process::run(&ffprobe, &args, Some(&home.root), Some(PROBE_TIMEOUT)) {
            if !out.timed_out && out.success() && !out.stdout.trim().is_empty() {
                if let Some(info) = parse_ffprobe_json(&out.stdout) {
                    return info;
                }
            }
        }
    }

    let args = vec!["-i".to_owned(), path_arg(video)];
    match process::run(
        &home.ffmpeg_path(),
        &args,
        Some(&home.root),
        Some(PROBE_TIMEOUT),
    ) {
        Ok(out) => parse_ffmpeg_probe_output(&out.stderr),
        Err(_) => VideoInfo::default(),
    }
}

fn fps_text(fps: f64) -> String {
    if fps.fract() == 0.0 {
        format!("{fps:.1}")
    } else {
        format!("{fps}")
    }
}

// ---------------------------------------------------------------------------
// Single-pass video: issue #3, in-process realesrgan filter
// ---------------------------------------------------------------------------

/// Where the single-pass filter chain should land.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VideoTarget {
    /// Scale mode: target = source * scale, even-sized.
    Scale(f64),
    /// Dimension mode: contain (crop=false) or cover+crop (crop=true).
    Dimension {
        src_w: u32,
        src_h: u32,
        target_w: u32,
        target_h: u32,
        crop: bool,
    },
}

/// Build the -vf filter chain for the single-pass pipeline:
/// realesrgan=model=..:model_path=.. then scale/crop/contain, and for GIF
/// fps=10 + palette generation/use.
///
/// In scale mode the 4x model output (iw/ih) is scaled to
/// trunc(iw*scale/8)*2 (even-sized target). In dimension mode the model
/// output is resized to the target (mid size + center crop for cover).
pub fn build_video_filter_chain(
    model: &str,
    model_path: &str,
    target: &VideoTarget,
    output_format: &str,
) -> String {
    let sr = realesrgan_filter(model, model_path);
    let chain = match target {
        VideoTarget::Scale(scale) => {
            format!("{sr},scale=trunc(iw*{scale}/8)*2:trunc(ih*{scale}/8)*2:flags=lanczos")
        }
        VideoTarget::Dimension {
            src_w,
            src_h,
            target_w,
            target_h,
            crop,
        } => {
            let plan = compute_dimension_from_size(*src_w, *src_h, *target_w, *target_h, *crop);
            if *crop {
                format!(
                    "{sr},scale={}:{}:flags=lanczos,crop={}:{}",
                    plan.mid_w, plan.mid_h, plan.final_w, plan.final_h
                )
            } else {
                format!("{sr},scale={}:{}:flags=lanczos", plan.final_w, plan.final_h)
            }
        }
    };
    if output_format == "gif" {
        format!("{chain},fps=10,split[s0][s1];[s0]palettegen[p];[s1][p]paletteuse")
    } else {
        chain
    }
}

/// Single-pass video upscale: one ffmpeg command using the in-process
/// realesrgan filter. Progress comes from ffmpeg -progress pipe:1
/// (out_time_us against the source duration) via run_streaming.
///
/// The callback receives the overall percentage (2..=99).
pub fn single_pass_video<F>(
    home: &Home,
    video: &Path,
    output: &Path,
    chain: &str,
    output_format: &str,
    fps: f64,
    duration: Option<f64>,
    timeout: Duration,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u32) + Send,
{
    if !video.is_file() {
        return Err(format!("Video file not found: {}", video.display()));
    }
    ensure_parent(output)?;
    require_realesrgan_filter(home)?;
    // One GPU inference at a time: single-pass video holds the same
    // process-wide slot as still images for the whole ffmpeg child lifetime.
    let _gpu = GpuSectionGuard::enter();
    let ffmpeg = home.ffmpeg_path();

    let mut args: Vec<String> = vec!["-hide_banner".to_owned(), "-i".to_owned(), path_arg(video)];
    args.push("-vf".to_owned());
    args.push(chain.to_owned());

    if output_format == "gif" {
        args.extend(as_args(&["-progress", "pipe:1", "-nostats", "-y"]));
        args.push(path_arg(output));
    } else {
        args.extend(as_args(&[
            "-map",
            "0:v:0",
            "-map",
            "0:a:0?",
            "-c:a",
            "copy",
            "-c:v",
            "libx264",
            "-r",
            &fps_text(fps),
            "-pix_fmt",
            "yuv420p",
            "-progress",
            "pipe:1",
            "-nostats",
            "-y",
        ]));
        args.push(path_arg(output));
    }

    let _ = crate::logging::info(
        "sd_enhance.video",
        &format!("single-pass video: {}", command_line(&ffmpeg, &args)),
    );

    let mut last_pct: u32 = 0;
    let out = process::run_streaming(&ffmpeg, &args, Some(&home.root), Some(timeout), |line| {
        // -progress pipe:1 emits out_time_us=<microseconds> (and frame=..).
        // Progress mirrors the legacy formula: min(99, max(2, int(secs/dur*98)+1)).
        if let Some(value) = line.trim().strip_prefix("out_time_us=") {
            if let (Ok(us), Some(total)) = (value.trim().parse::<i64>(), duration) {
                if total > 0.0 {
                    let secs = us as f64 / 1_000_000.0;
                    let pct = ((secs / total * 98.0) as i64 + 1).clamp(2, 99) as u32;
                    if pct > last_pct {
                        last_pct = pct;
                        on_progress(pct);
                    }
                }
            }
        }
    })
    .map_err(|e| format!("Failed to start ffmpeg: {}", e.message))?;

    if out.timed_out {
        // Do not leave a half-written output behind on timeout (L-2): ffmpeg
        // may already have created/partially written the file.
        let _ = fs::remove_file(output);
        let message = format!("视频放大超时（{} 秒），已终止", timeout.as_secs());
        let _ = crate::logging::error("sd_enhance.video", &message);
        return Err(message);
    }
    if !out.success() {
        let _ = fs::remove_file(output);
        let tail = out.stderr_tail(500);
        let message = if tail.is_empty() {
            format!(
                "Video upscale failed: ffmpeg 退出码 {}",
                out.code.unwrap_or(-1)
            )
        } else {
            format!("Video upscale failed: {tail}")
        };
        let _ = crate::logging::error("sd_enhance.video", &message);
        return Err(message);
    }
    if !output.is_file() {
        let _ = fs::remove_file(output);
        return Err("Video upscale failed: no output file produced".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_escape_applies_both_option_and_filtergraph_levels() {
        // Option level escapes \ ' :, then graph level escapes \ ' [ ] , ;
        // (so \ and ' are escaped twice and : ends up as \\:).
        assert_eq!(
            filter_escape(r"C:\my models\it's:model"),
            r"C\\:\\\\my models\\\\it\\\'s\\:model"
        );
        assert_eq!(filter_escape("tools/models"), "tools/models");
        // Graph-level characters: comma, semicolon and brackets.
        assert_eq!(filter_escape("a,b;c[d]"), r"a\,b\;c\[d\]");
        assert_eq!(filter_escape("a:b"), r"a\\:b");
        assert_eq!(filter_escape(r"a\b"), r"a\\\\b");
        assert_eq!(filter_escape("a'b"), r"a\\\'b");
        // A realistic custom model stem from disk.
        assert_eq!(filter_escape("my,model;x[y]'z"), r"my\,model\;x\[y\]\\\'z");
    }

    #[test]
    fn model_path_is_relative_with_forward_slashes() {
        let home = Home::explicit(r"D:\CODE\RE4x");
        assert_eq!(model_path_relative(&home), "tools/models");
    }

    #[test]
    fn ffmpeg_probe_parser_handles_the_demo_video_output() {
        let text = r#"Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'onepiece_demo.mp4':
  Duration: 00:00:07.55, start: 0.000000, bitrate: 627 kb/s
  Stream #0:0[0x1](und): Video: h264 (avc1 / 0x31637661), yuv420p(progressive), 640x480 [SAR 1:1 DAR 4:3], 303 kb/s, 23.98 fps, 23.98 tbr, 19184 tbn (default)
"#;
        let info = parse_ffmpeg_probe_output(text);
        assert_eq!(info.duration, Some(7.55));
        assert_eq!(info.fps, 23.98);
        assert_eq!(info.width, Some(640));
        assert_eq!(info.height, Some(480));
    }

    #[test]
    fn ffmpeg_probe_parser_defaults_and_tbr_fallback() {
        let info = parse_ffmpeg_probe_output("no media here");
        assert_eq!(info.fps, 24.0);
        assert_eq!(info.duration, None);
        assert_eq!(info.width, None);
        let text = "  Duration: 01:02:03.50, start: 0\n  Stream #0:0: Video: vp9, yuv420p, 1920x1080, 29.97 tbr";
        let info = parse_ffmpeg_probe_output(text);
        assert_eq!(info.duration, Some(3723.5));
        assert_eq!(info.fps, 29.97);
        assert_eq!(info.width, Some(1920));
        assert_eq!(info.height, Some(1080));
    }

    #[test]
    fn ffprobe_json_prefers_avg_frame_rate_and_reads_format() {
        let json = r#"{
            "streams": [
                {"codec_type": "audio"},
                {"codec_type": "video", "avg_frame_rate": "24000/1001", "r_frame_rate": "24/1", "width": 640, "height": 480}
            ],
            "format": {"duration": "7.550000"}
        }"#;
        let info = parse_ffprobe_json(json).expect("valid json");
        assert_eq!(info.width, Some(640));
        assert_eq!(info.height, Some(480));
        assert_eq!(info.fps, 23.98);
        assert_eq!(info.duration, Some(7.55));
        assert!(parse_ffprobe_json("not json").is_none());
    }

    #[test]
    fn image_headers_of_repo_assets_are_read() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let (w, h) =
            image_dimensions(&root.join("test-data").join("input.jpg")).expect("input.jpg");
        assert_eq!((w, h), (220, 220));
        let (w, h) =
            image_dimensions(&root.join("test-data").join("input2.jpg")).expect("input2.jpg");
        assert_eq!((w, h), (256, 256));
    }

    #[test]
    fn video_filter_chains_match_legacy_shapes() {
        let scale = build_video_filter_chain(
            "realesrgan-x4plus-anime",
            "tools/models",
            &VideoTarget::Scale(2.0),
            "mp4",
        );
        assert_eq!(
            scale,
            "realesrgan=model=realesrgan-x4plus-anime:model_path=tools/models,scale=trunc(iw*2/8)*2:trunc(ih*2/8)*2:flags=lanczos"
        );

        // 640x480 -> 600x400 contain: min ratio 0.8333 -> 532x400 (even).
        let contain = build_video_filter_chain(
            "m",
            "tools/models",
            &VideoTarget::Dimension {
                src_w: 640,
                src_h: 480,
                target_w: 600,
                target_h: 400,
                crop: false,
            },
            "mp4",
        );
        assert!(
            contain.ends_with(",scale=532:400:flags=lanczos"),
            "{contain}"
        );
        // cover: 640x480 -> 600x400: cover scale 0.9375 -> mid 600x450, crop 600x400.
        let cover = build_video_filter_chain(
            "m",
            "tools/models",
            &VideoTarget::Dimension {
                src_w: 640,
                src_h: 480,
                target_w: 600,
                target_h: 400,
                crop: true,
            },
            "mp4",
        );
        assert!(
            cover.ends_with(",scale=600:450:flags=lanczos,crop=600:400"),
            "{cover}"
        );

        let gif = build_video_filter_chain("m", "tools/models", &VideoTarget::Scale(2.0), "gif");
        assert!(
            gif.ends_with(",fps=10,split[s0][s1];[s0]palettegen[p];[s1][p]paletteuse"),
            "{gif}"
        );
    }

    #[test]
    fn filter_list_parser_accepts_only_a_registered_realesrgan_filter() {
        let listing = "Filters:\n  T.. = Timeline support\n  ... realesrgan        V->V       Real-ESRGAN 4x super-resolution\n  ... scale            V->V       Scale the input video size\n";
        assert!(filter_list_has_realesrgan(listing));
        // A filter whose name merely starts with realesrgan is not the filter.
        assert!(!filter_list_has_realesrgan(
            "  ... realesrgan_variant  V->V  something\n  ... scale V->V\n"
        ));
        assert!(!filter_list_has_realesrgan("realesrgan\n"));
        assert!(!filter_list_has_realesrgan(""));
    }

    #[test]
    fn realesrgan_filter_escapes_model_and_path() {
        assert_eq!(
            realesrgan_filter("realesrgan-x4plus-anime", "tools/models"),
            "realesrgan=model=realesrgan-x4plus-anime:model_path=tools/models"
        );
        assert_eq!(
            realesrgan_filter("a:b", r"my models\x"),
            r"realesrgan=model=a\\:b:model_path=my models\\\\x"
        );
        // Model stems are file names on disk and may contain graph specials.
        assert_eq!(
            realesrgan_filter("my,model;x[y]'z", "tools/models"),
            r"realesrgan=model=my\,model\;x\[y\]\\\'z:model_path=tools/models"
        );
    }

    #[test]
    fn model_output_dimensions_follow_the_fixed_4x_then_lanczos_rule() {
        // 220x220 @ 2x, 256x256 @ 2x, 220x220 @ 4x and @ 1x.
        assert_eq!(model_output_dimensions(220, 220, 2.0), (440, 440));
        assert_eq!(model_output_dimensions(256, 256, 2.0), (512, 512));
        assert_eq!(model_output_dimensions(220, 220, 4.0), (880, 880));
        assert_eq!(model_output_dimensions(220, 220, 1.0), (220, 220));
        // 2x and dimension effective_scale share the same arithmetic:
        // 4x frame 880 * (2.0 / 4) = 440; 880 * ((400/220) / 4) = 400.
        assert_eq!(model_output_dimensions(220, 220, 0.5 * 4.0), (440, 440));
        assert_eq!(model_output_dimensions(220, 220, 400.0 / 220.0), (400, 400));
        // Ties round to even exactly like the old engine-4x + resize_by_scale pair.
        // 61*4=244, factor 0.125 -> 30.5 -> 30; 63*4=252 * 0.125 -> 31.5 -> 32.
        assert_eq!(model_output_dimensions(61, 63, 0.5), (30, 32));
        assert_eq!(scaled_dimension(244, 0.5 / 4.0), 30);
        assert_eq!(scaled_dimension(252, 0.5 / 4.0), 32);
        // Non-square sources keep independent width/height.
        assert_eq!(model_output_dimensions(640, 480, 2.0), (1280, 960));
    }

    #[test]
    fn missing_filter_message_is_actionable_and_never_mentions_an_engine_fallback() {
        let message = missing_filter_message();
        assert!(message.contains("realesrgan"));
        assert!(message.contains("ffmpeg"));
        assert!(message.contains("发行包"));
        assert!(!message.to_lowercase().contains("fallback"));
        assert!(!message.contains("realesrgan-ncnn-vulkan"));
    }

    #[test]
    fn require_filter_reports_missing_ffmpeg_actionably_without_spawning() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::explicit(dir.path());
        let err = require_realesrgan_filter(&home).unwrap_err();
        assert!(err.contains("ffmpeg"), "{err}");
        assert!(err.contains("发行包"), "{err}");
    }

    #[test]
    fn gpu_section_guard_serializes_critical_sections_and_reports_diagnostics() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Barrier};

        reset_gpu_inference_diagnostics();
        let active = Arc::new(AtomicUsize::new(0));
        let max = Arc::new(AtomicUsize::new(0));
        // Three workers plus the main test thread wait on the same barrier.
        let barrier = Arc::new(Barrier::new(4));
        let mut handles = Vec::new();
        for _ in 0..3 {
            let active = Arc::clone(&active);
            let max = Arc::clone(&max);
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                let _gpu = GpuSectionGuard::enter();
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                max.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(70));
                active.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        barrier.wait();
        for handle in handles {
            handle.join().expect("gpu guard worker");
        }
        assert_eq!(active.load(Ordering::SeqCst), 0, "all guards released");
        assert_eq!(
            max.load(Ordering::SeqCst),
            1,
            "critical sections overlapped"
        );
        assert_eq!(
            gpu_inference_diagnostics(),
            (0, 1, 3),
            "diagnostics read back"
        );
    }

    #[test]
    fn blend_pass_through_requires_matching_extensions() {
        assert!(same_image_extension(
            Path::new("a/stg1_ab.png"),
            Path::new("out/x.png")
        ));
        assert!(same_image_extension(
            Path::new("a/stg1_AB.PNG"),
            Path::new("out/x.png")
        ));
        assert!(!same_image_extension(
            Path::new("a/stg1_ab.png"),
            Path::new("out/x.jpg")
        ));
        assert!(!same_image_extension(
            Path::new("noext"),
            Path::new("out.png")
        ));
    }

    fn push_u16(out: &mut Vec<u8>, value: u16, little: bool) {
        if little {
            out.extend_from_slice(&value.to_le_bytes());
        } else {
            out.extend_from_slice(&value.to_be_bytes());
        }
    }

    fn push_u32(out: &mut Vec<u8>, value: u32, little: bool) {
        if little {
            out.extend_from_slice(&value.to_le_bytes());
        } else {
            out.extend_from_slice(&value.to_be_bytes());
        }
    }

    /// Handcraft a classic TIFF whose first IFD is at offset 8 with the given
    /// (tag, type, count, inline value) entries and no next directory.
    fn classic_tiff(entries: &[(u16, u16, u32, u32)], little: bool) -> Vec<u8> {
        let mut out: Vec<u8> = if little {
            b"II*\0".to_vec()
        } else {
            b"MM\0*".to_vec()
        };
        push_u32(&mut out, 8, little);
        push_u16(&mut out, entries.len() as u16, little);
        for &(tag, field_type, count, value) in entries {
            push_u16(&mut out, tag, little);
            push_u16(&mut out, field_type, little);
            push_u32(&mut out, count, little);
            match field_type {
                1 => {
                    out.push(value as u8);
                    out.extend_from_slice(&[0, 0, 0]);
                }
                3 => {
                    push_u16(&mut out, value as u16, little);
                    push_u16(&mut out, 0, little);
                }
                _ => push_u32(&mut out, value, little),
            }
        }
        push_u32(&mut out, 0, little);
        out
    }

    #[test]
    fn tiff_header_reads_first_ifd_dimensions_for_both_byte_orders() {
        // Little-endian: ImageWidth SHORT 640, ImageLength LONG 480.
        let le = classic_tiff(&[(256, 3, 1, 640), (257, 4, 1, 480)], true);
        assert_eq!(detect_image_dimensions(&le), Some((640, 480)));
        // Big-endian, reversed tag order, SHORT width + LONG height.
        let be = classic_tiff(&[(257, 4, 1, 1080), (256, 3, 1, 1920)], false);
        assert_eq!(detect_image_dimensions(&be), Some((1920, 1080)));
        // Big-endian SHORT height stored inline in the first two value bytes.
        let be_short = classic_tiff(&[(256, 4, 1, 800), (257, 3, 1, 600)], false);
        assert_eq!(detect_image_dimensions(&be_short), Some((800, 600)));
        // BYTE-type width and unrelated entries before the dimension tags.
        let mixed = classic_tiff(
            &[
                (258, 3, 1, 8),
                (259, 3, 1, 1),
                (256, 1, 1, 33),
                (257, 4, 1, 17),
            ],
            true,
        );
        assert_eq!(detect_image_dimensions(&mixed), Some((33, 17)));
        // Extra directory entries after the dimension tags are fine.
        let many = classic_tiff(
            &[
                (270, 2, 0, 0),
                (305, 2, 0, 0),
                (256, 4, 1, 77),
                (257, 4, 1, 55),
                (999, 4, 1, 123),
            ],
            true,
        );
        assert_eq!(detect_image_dimensions(&many), Some((77, 55)));
    }

    #[test]
    fn tiff_header_rejects_truncated_malformed_bigtiff_and_zero_sizes_without_panicking() {
        let valid = classic_tiff(&[(256, 4, 1, 100), (257, 4, 1, 50)], true);
        assert_eq!(detect_image_dimensions(&valid), Some((100, 50)));
        // Every prefix truncation must return None, never panic or read OOB.
        for cut in 0..valid.len() {
            let _ = detect_image_dimensions(&valid[..cut]);
        }
        assert!(detect_image_dimensions(&valid[..20]).is_none());
        // IFD offset past the end / inside the 8-byte header.
        let mut bad_offset = valid.clone();
        bad_offset[4..8].copy_from_slice(&0xFFFF_FF00u32.to_le_bytes());
        assert!(detect_image_dimensions(&bad_offset).is_none());
        let mut header_offset = valid.clone();
        header_offset[4..8].copy_from_slice(&4u32.to_le_bytes());
        assert!(detect_image_dimensions(&header_offset).is_none());
        // An absurd entry count must be rejected by checked arithmetic.
        let mut huge_count = valid.clone();
        huge_count[8..10].copy_from_slice(&0xFFFFu16.to_le_bytes());
        assert!(detect_image_dimensions(&huge_count).is_none());
        // Missing ImageLength, zero width, unsupported field type / count.
        assert!(detect_image_dimensions(&classic_tiff(&[(256, 4, 1, 100)], true)).is_none());
        assert!(
            detect_image_dimensions(&classic_tiff(&[(256, 4, 1, 0), (257, 4, 1, 50)], true))
                .is_none()
        );
        assert!(
            detect_image_dimensions(&classic_tiff(&[(256, 5, 1, 100), (257, 4, 1, 50)], true))
                .is_none()
        );
        assert!(
            detect_image_dimensions(&classic_tiff(&[(256, 4, 2, 100), (257, 4, 1, 50)], true))
                .is_none()
        );
        // BigTIFF magic 43 is explicitly not accepted.
        let bigtiff = b"II+\0\x08\0\0\0\x10\0\0\0\0\0\0\0".to_vec();
        assert!(detect_image_dimensions(&bigtiff).is_none());
        // Short non-TIFF garbage never reaches the TIFF parser as a match.
        assert!(detect_image_dimensions(b"II*").is_none());
        assert!(detect_image_dimensions(b"not an image at all....").is_none());
    }
}
