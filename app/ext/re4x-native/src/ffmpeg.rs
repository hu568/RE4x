//! ffmpeg / ffprobe adapter: image resize, crop, blend, video probe, the
//! single-pass realesrgan video filter pipeline, and the legacy two-pass
//! helpers (frame extraction + merge).
//!
//! All arguments are passed as explicit vectors (no shell). ffmpeg runs with
//! its working directory at home.root so the relative model path in the
//! single-pass filter graph needs no fragile absolute-path escaping.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::params::{compute_dimension_from_size, round_half_even};
use crate::paths::Home;
use crate::process::{self, ProcessOutput};

/// Timeout for ordinary image operations (resize / crop / blend).
pub const IMAGE_TIMEOUT: Duration = Duration::from_secs(120);
/// Timeout for a probe (ffprobe or ffmpeg -i).
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
/// Timeout for the legacy frame extraction step.
pub const EXTRACT_TIMEOUT: Duration = Duration::from_secs(600);
/// Timeout for the legacy frame merge step.
pub const MERGE_TIMEOUT: Duration = Duration::from_secs(600);
/// Timeout for the single-pass video filter (long videos are slow).
pub const SINGLE_PASS_TIMEOUT: Duration = Duration::from_secs(7200);

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

/// Escape a value for use as a filter option inside an ffmpeg filtergraph
/// string: backslash, single quote and colon get a leading backslash
/// (legacy _ffmpeg_filter_escape).
pub fn filter_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 8);
    for ch in value.chars() {
        if matches!(ch, '\\' | '\'' | ':') {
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
    let out = process::run(&ffmpeg, args, Some(&home.root), Some(timeout)).map_err(|e| {
        format!("无法启动 ffmpeg（{}）：{e}", ffmpeg.display())
    })?;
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
/// BMP, WebP). Only the header bytes are examined; pixel data is never
/// decoded, so multi-hundred-megapixel sources are fine.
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
    None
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
        let is_sof = (0xC0..=0xCF).contains(&marker) && marker != 0xC4 && marker != 0xC8 && marker != 0xCC;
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
pub fn resize(home: &Home, input: &Path, output: &Path, width: u32, height: u32) -> Result<(), String> {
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
pub fn crop(home: &Home, input: &Path, output: &Path, width: u32, height: u32) -> Result<(), String> {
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

/// Blend two images with ffmpeg's overlay blend filter
/// (all_mode=overlay:all_opacity=<ratio>). ratio <= 0 copies A, ratio >= 1
/// copies B (no ffmpeg call); both inputs are validated first as in the
/// legacy mixer. Different dimensions scale B to A's size with
/// aspect-preserving padding, then blend.
pub fn blend(home: &Home, a: &Path, b: &Path, output: &Path, ratio: f64) -> Result<(), String> {
    if !a.is_file() {
        return Err(format!("Input A not found: {}", a.display()));
    }
    if !b.is_file() {
        return Err(format!("Input B not found: {}", b.display()));
    }
    ensure_parent(output)?;

    // Ratio extremes: pure pass-through copy of one input.
    if ratio <= 0.0 {
        fs::copy(a, output).map_err(|e| format!("复制混合输入失败：{e}"))?;
        return Ok(());
    }
    if ratio >= 1.0 {
        fs::copy(b, output).map_err(|e| format!("复制混合输入失败：{e}"))?;
        return Ok(());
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

fn filter_cache() -> &'static Mutex<HashMap<PathBuf, bool>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, bool>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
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
    for line in out.stdout.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 2 && parts[1] == "realesrgan" {
            return true;
        }
    }
    false
}

/// Cached detection of the in-process realesrgan ffmpeg filter (the custom
/// issue-#3 build). Cached per ffmpeg path.
pub fn detect_realesrgan_filter(home: &Home) -> bool {
    detect_realesrgan_filter_at(&home.ffmpeg_path())
}

pub fn detect_realesrgan_filter_at(ffmpeg: &Path) -> bool {
    let key = ffmpeg.to_path_buf();
    if let Some(hit) = filter_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .copied()
    {
        return hit;
    }
    let available = probe_realesrgan_filter(&key);
    filter_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, available);
    let _ = crate::logging::info(
        "sd_enhance.ffmpeg",
        if available {
            "ffmpeg realesrgan filter: available (single-pass video pipeline)"
        } else {
            "ffmpeg realesrgan filter: NOT available (legacy two-pass video pipeline)"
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

/// What probe_video_info learned about a video (unknown fields stay None;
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
                let fps_str = stream.get(key).and_then(serde_json::Value::as_str).unwrap_or("");
                if let Some((num, den)) = fps_str.split_once('/') {
                    if let (Ok(num), Ok(den)) = (num.trim().parse::<f64>(), den.trim().parse::<f64>()) {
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
            info.width = stream.get("width").and_then(serde_json::Value::as_u64).map(|v| v as u32);
            info.height = stream.get("height").and_then(serde_json::Value::as_u64).map(|v| v as u32);
            break;
        }
    }
    if let Some(duration) = data
        .get("format")
        .and_then(|f| f.get("duration"))
        .and_then(|d| d.as_f64().or_else(|| d.as_str().and_then(|s| s.parse::<f64>().ok())))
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
        if let Some(fps) = number_before_word(section, "fps").or_else(|| number_before_word(section, "tbr")) {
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
    match process::run(&home.ffmpeg_path(), &args, Some(&home.root), Some(PROBE_TIMEOUT)) {
        Ok(out) => parse_ffmpeg_probe_output(&out.stderr),
        Err(_) => VideoInfo::default(),
    }
}

/// Frame rate of video via probe_video_info (default 24.0).
pub fn detect_fps(home: &Home, video: &Path) -> f64 {
    probe_video_info(home, video).fps
}

fn fps_text(fps: f64) -> String {
    if fps.fract() == 0.0 {
        format!("{fps:.1}")
    } else {
        format!("{fps}")
    }
}

// ---------------------------------------------------------------------------
// Single-pass video (issue #3: in-process realesrgan filter)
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
    let sr = format!(
        "realesrgan=model={}:model_path={}",
        filter_escape(model),
        filter_escape(model_path)
    );
    let chain = match target {
        VideoTarget::Scale(scale) => format!(
            "{sr},scale=trunc(iw*{scale}/8)*2:trunc(ih*{scale}/8)*2:flags=lanczos"
        ),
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
        let message = format!("视频放大超时（{} 秒），已终止", timeout.as_secs());
        let _ = crate::logging::error("sd_enhance.video", &message);
        return Err(message);
    }
    if !out.success() {
        let tail = out.stderr_tail(500);
        let message = if tail.is_empty() {
            format!("Video upscale failed: ffmpeg 退出码 {}", out.code.unwrap_or(-1))
        } else {
            format!("Video upscale failed: {tail}")
        };
        let _ = crate::logging::error("sd_enhance.video", &message);
        return Err(message);
    }
    if !output.is_file() {
        return Err("Video upscale failed: no output file produced".to_owned());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Legacy two-pass video helpers (extract frames -> engine -> resize -> merge)
// ---------------------------------------------------------------------------

/// Extract frames as high-quality JPEGs with constant frame rate:
/// -i video -qscale:v 1 -fps_mode cfr -r fps -start_number 1 -y frames/frame%08d.jpg.
pub fn extract_frames(
    home: &Home,
    video: &Path,
    frames_dir: &Path,
    fps: f64,
) -> Result<(), String> {
    fs::create_dir_all(frames_dir)
        .map_err(|e| format!("无法创建抽帧目录 {}：{e}", frames_dir.display()))?;
    let pattern = frames_dir.join("frame%08d.jpg");
    let args = vec![
        "-i".to_owned(),
        path_arg(video),
        "-qscale:v".to_owned(),
        "1".to_owned(),
        "-fps_mode".to_owned(),
        "cfr".to_owned(),
        "-r".to_owned(),
        fps_text(fps),
        "-start_number".to_owned(),
        "1".to_owned(),
        "-y".to_owned(),
        path_arg(&pattern),
    ];
    run_ffmpeg_checked(home, &args, EXTRACT_TIMEOUT, "Frame extraction", 500).map(|_| ())
}

/// Merge resized frames back into a video.
///
/// - gif: palette generation + use (fps=10,scale=iw:ih:flags=lanczos,...).
/// - mp4/mov: libx264 + yuv420p, audio copied from the source video
///   (-map 0:v:0 -map 1:a:0? -c:a copy ... -shortest); the container is
///   chosen by the output extension.
pub fn merge_frames(
    home: &Home,
    video: &Path,
    out_frames_dir: &Path,
    output: &Path,
    output_format: &str,
    fps: f64,
) -> Result<(), String> {
    ensure_parent(output)?;
    let pattern = out_frames_dir.join("frame%08d.jpg");
    let fmt = fps_text(fps);
    let args: Vec<String> = if output_format == "gif" {
        vec![
            "-start_number".to_owned(),
            "1".to_owned(),
            "-framerate".to_owned(),
            fmt,
            "-i".to_owned(),
            path_arg(&pattern),
            "-vf".to_owned(),
            "fps=10,scale=iw:ih:flags=lanczos,split[s0][s1];[s0]palettegen[p];[s1][p]paletteuse"
                .to_owned(),
            "-y".to_owned(),
            path_arg(output),
        ]
    } else {
        vec![
            "-start_number".to_owned(),
            "1".to_owned(),
            "-framerate".to_owned(),
            fmt.clone(),
            "-i".to_owned(),
            path_arg(&pattern),
            "-i".to_owned(),
            path_arg(video),
            "-map".to_owned(),
            "0:v:0".to_owned(),
            "-map".to_owned(),
            "1:a:0?".to_owned(),
            "-c:a".to_owned(),
            "copy".to_owned(),
            "-c:v".to_owned(),
            "libx264".to_owned(),
            "-r".to_owned(),
            fmt,
            "-pix_fmt".to_owned(),
            "yuv420p".to_owned(),
            "-shortest".to_owned(),
            "-y".to_owned(),
            path_arg(output),
        ]
    };
    run_ffmpeg_checked(home, &args, MERGE_TIMEOUT, "Frame merge", 500).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_escape_escapes_backslash_quote_colon() {
        assert_eq!(
            filter_escape(r"C:\my models\it's:model"),
            r"C\:\\my models\\it\'s\:model"
        );
        assert_eq!(filter_escape("tools/models"), "tools/models");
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
        let (w, h) = image_dimensions(&root.join("test-data").join("input.jpg")).expect("input.jpg");
        assert_eq!((w, h), (220, 220));
        let (w, h) = image_dimensions(&root.join("test-data").join("input2.jpg")).expect("input2.jpg");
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
            &VideoTarget::Dimension { src_w: 640, src_h: 480, target_w: 600, target_h: 400, crop: false },
            "mp4",
        );
        assert!(contain.ends_with(",scale=532:400:flags=lanczos"), "{contain}");
        // cover: 640x480 -> 600x400: cover scale 0.9375 -> mid 600x450, crop 600x400.
        let cover = build_video_filter_chain(
            "m",
            "tools/models",
            &VideoTarget::Dimension { src_w: 640, src_h: 480, target_w: 600, target_h: 400, crop: true },
            "mp4",
        );
        assert!(cover.ends_with(",scale=600:450:flags=lanczos,crop=600:400"), "{cover}");

        let gif = build_video_filter_chain("m", "tools/models", &VideoTarget::Scale(2.0), "gif");
        assert!(gif.ends_with(",fps=10,split[s0][s1];[s0]palettegen[p];[s1][p]paletteuse"), "{gif}");
    }
}
