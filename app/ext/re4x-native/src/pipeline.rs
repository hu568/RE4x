//! Blocking job entry points for the four task kinds.
//!
//! These mirror the legacy Python service (server/core.py):
//!
//! - every image goes through the models fixed 4x output, then ffmpeg
//!   lanczos-resizes it to the requested scale / dimension;
//! - single images land in TMP/single/out_<32hex>.<ext>;
//! - batch files and directories land in TMP/results/<task_id>/<legacy name>
//!   or, for a directory with an explicit output folder, in that folder;
//! - videos land in TMP/results/<task_id>/output.<fmt>; when ffmpeg registers
//!   the in-process realesrgan filter the whole video is one single-pass
//!   command, otherwise the legacy extract -> engine -> resize -> merge
//!   pipeline runs;
//! - optional second model + mix_ratio > 0 blends two model outputs with
//!   ffmpeg before the dimension adjust step.
//!
//! Progress is reported through ProgressFn(stage, progress, stage_done,
//! stage_total). Progress never decreases within one job and reaches
//! Done/100 only right before Ok is returned. Intermediates are removed on
//! success and on failure. On failure the caller (api.rs) keeps the task in
//! Failed with the returned message.

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::api_types::{Stage, TaskResult};
use crate::engine;
use crate::ffmpeg::{self, VideoTarget};
use crate::naming;
use crate::params::{compute_dimension_from_size, is_image_path, is_video_path, DimensionPlan, ParsedParams};
use crate::paths::Home;

/// Progress callback: (stage, progress 0..=100, stage_done, stage_total).
pub type ProgressFn<'a> = dyn Fn(Stage, u32, Option<u32>, Option<u32>) + Send + Sync + 'a;

// ---------------------------------------------------------------------------
// Path + cleanup helpers
// ---------------------------------------------------------------------------

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn basename(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Make raw absolute (relative paths are anchored at the app root, like the
/// legacy service ran with cwd at the app root) and lexically resolve "."
/// and ".." without touching the filesystem (no canonicalize "\\?\" prefix).
fn normalize(base: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    let joined = if p.is_absolute() { p.to_path_buf() } else { base.join(p) };
    let mut out = PathBuf::new();
    for comp in joined.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn cleanup_file(path: &Path) {
    if path.is_file() {
        let _ = fs::remove_file(path);
    }
}

fn cleanup_dir(path: &Path) {
    if path.is_dir() {
        let _ = fs::remove_dir_all(path);
    }
}

fn create_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|e| format!("无法创建目录 {}：{e}", path.display()))
}

// ---------------------------------------------------------------------------
// Progress window: maps per-file fractions into an overall 0..=99 band
// ---------------------------------------------------------------------------

struct Window {
    base: u32,
    span: u32,
    last: u32,
}

impl Window {
    fn new(base: u32, span: u32) -> Self {
        Self {
            base,
            span,
            last: base.saturating_sub(1),
        }
    }

    /// Report a stage at a fraction (0.0..=1.0) of this file's progress band.
    /// Progress is monotonic inside the window and capped at 100.
    fn at(
        &mut self,
        stage: Stage,
        fraction: f64,
        done: Option<u32>,
        total: Option<u32>,
        report: &ProgressFn,
    ) {
        let raw = self.base as f64 + self.span as f64 * fraction.clamp(0.0, 1.0);
        let mut pct = raw.floor() as u32;
        if pct < self.last {
            pct = self.last;
        }
        if pct > 100 {
            pct = 100;
        }
        self.last = pct;
        report(stage, pct, done, total);
    }
}

fn done_report(report: &ProgressFn) {
    report(Stage::Finalizing, 99, None, None);
    report(Stage::Done, 100, None, None);
}

// ---------------------------------------------------------------------------
// Image pipeline
// ---------------------------------------------------------------------------

/// One model pass: 4x engine upscale into a temp PNG, then ffmpeg lanczos
/// resize to target_scale / 4.0. The temp PNG is always removed.
fn stage_pipeline(
    home: &Home,
    input: &Path,
    output: &Path,
    model: &str,
    target_scale: f64,
    window: &mut Window,
    report: &ProgressFn,
    start: f64,
    end: f64,
) -> Result<(), String> {
    let tmp_4x = naming::temp_4x_path(&home.tmp_dir());
    window.at(Stage::Upscaling, start, None, None, report);
    if let Err(e) = engine::upscale(home, input, &tmp_4x, model, 4, "png") {
        cleanup_file(&tmp_4x);
        return Err(format!("Model upscale failed: {e}"));
    }
    window.at(Stage::Resizing, start + (end - start) * 0.60, None, None, report);
    let result = ffmpeg::resize_by_scale(home, &tmp_4x, output, target_scale / 4.0);
    cleanup_file(&tmp_4x);
    result
}

/// Single-stage (one model) or two-stage (two models + blend) pipeline
/// producing output. In dimension mode output is still the staged file that
/// receives the final exact resize / center-crop afterwards.
fn run_stages(
    home: &Home,
    input: &Path,
    output: &Path,
    parsed: &ParsedParams,
    target_scale: f64,
    dim_mode: bool,
    window: &mut Window,
    report: &ProgressFn,
) -> Result<(), String> {
    let tmp_dir = home.tmp_dir();

    if let Some(model2) = parsed.model2.as_deref() {
        if parsed.mix_ratio > 0.0 {
            let tmp1 = naming::stage1_temp_path(&tmp_dir);
            let tmp2 = naming::stage2_temp_path(&tmp_dir);

            if let Err(e) = stage_pipeline(home, input, &tmp1, &parsed.model, target_scale, window, report, 0.02, 0.20) {
                cleanup_file(&tmp1);
                return Err(e);
            }
            if let Err(e) = stage_pipeline(home, input, &tmp2, model2, target_scale, window, report, 0.24, 0.42) {
                cleanup_file(&tmp1);
                cleanup_file(&tmp2);
                return Err(e);
            }

            let blend_fraction = if dim_mode { 0.62 } else { 0.90 };
            window.at(Stage::Blending, blend_fraction, None, None, report);
            let result = ffmpeg::blend(home, &tmp1, &tmp2, output, parsed.mix_ratio);
            cleanup_file(&tmp1);
            cleanup_file(&tmp2);
            return result;
        }
    }

    stage_pipeline(home, input, output, &parsed.model, target_scale, window, report, 0.03, 0.55)
}

/// Upscale one image to output, handling scale mode, dimension contain /
/// cover-crop, and optional two-model blending. Intermediates (and a partial
/// output) are removed on failure.
fn upscale_to_output(
    home: &Home,
    input: &Path,
    output: &Path,
    parsed: &ParsedParams,
    window: &mut Window,
    report: &ProgressFn,
) -> Result<(), String> {
    let dim_mode = parsed.is_dimension();
    let mut target_scale = parsed.target_scale.unwrap_or(2.0);
    let mut dim_plan: Option<DimensionPlan> = None;

    if dim_mode {
        let (src_w, src_h) = ffmpeg::image_dimensions(input)?;
        let plan = compute_dimension_from_size(
            src_w,
            src_h,
            parsed.final_w.unwrap_or(1),
            parsed.final_h.unwrap_or(1),
            parsed.crop,
        );
        target_scale = plan.effective_scale;
        dim_plan = Some(plan);
    }

    let tmp_dir = home.tmp_dir();
    let (staged, is_staged): (PathBuf, bool) = if dim_mode {
        let ext = output
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_else(|| "png".to_owned());
        (naming::dim_temp_path(&tmp_dir, &ext), true)
    } else {
        (output.to_path_buf(), false)
    };

    if let Err(e) = run_stages(home, input, &staged, parsed, target_scale, dim_mode, window, report) {
        cleanup_file(&staged);
        if !is_staged {
            cleanup_file(output);
        }
        return Err(e);
    }

    if dim_mode {
        let Some(plan) = dim_plan else {
            cleanup_file(&staged);
            return Err("internal error: dimension plan missing".to_string());
        };
        window.at(Stage::Resizing, 0.82, None, None, report);
        let adjusted = if parsed.crop {
            // cover: staged already fills the target box -> center-crop the overflow.
            ffmpeg::crop(home, &staged, output, plan.final_w, plan.final_h)
        } else {
            // contain: exact resize to the fit-inside dimensions.
            ffmpeg::resize(home, &staged, output, plan.final_w, plan.final_h)
        };
        cleanup_file(&staged);
        if let Err(e) = adjusted {
            cleanup_file(output);
            return Err(e);
        }
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// run_single
// ---------------------------------------------------------------------------

/// Upscale one image to TMP/single/out_<32hex>.<png|jpg>.
pub fn run_single(
    home: &Home,
    task_id: &str,
    input: &str,
    parsed: &ParsedParams,
    report: &ProgressFn,
) -> Result<Vec<TaskResult>, String> {
    let _ = task_id;
    report(Stage::Preparing, 1, None, None);

    let input_path = normalize(&home.root, input);
    if !input_path.is_file() {
        return Err(format!("Input file not found: {input}"));
    }
    if !is_image_path(&input_path) {
        return Err(format!("Unsupported image type: {input}"));
    }

    let tmp_dir = home.tmp_dir();
    create_dir(&tmp_dir)?;
    let single_dir = naming::single_dir(&tmp_dir);
    create_dir(&single_dir)?;
    let out_path = naming::single_output_path(&tmp_dir, &parsed.output_format);

    let mut window = Window::new(0, 99);
    upscale_to_output(home, &input_path, &out_path, parsed, &mut window, report)?;

    done_report(report);
    Ok(vec![TaskResult {
        path: path_string(&out_path),
        filename: basename(&out_path),
    }])
}

// ---------------------------------------------------------------------------
// run_files (batch)
// ---------------------------------------------------------------------------

/// Upscale multiple files into TMP/results/<task_id>/<legacy result name>.
/// Non-existent inputs are ignored, as in the legacy submit_files. A failure
/// of any existing image fails the task with the file name in the message.
pub fn run_files(
    home: &Home,
    task_id: &str,
    files: &[String],
    parsed: &ParsedParams,
    report: &ProgressFn,
) -> Result<Vec<TaskResult>, String> {
    report(Stage::Preparing, 1, None, None);

    let tmp_dir = home.tmp_dir();
    create_dir(&tmp_dir)?;
    let results_dir = naming::results_dir(&tmp_dir, task_id);
    create_dir(&results_dir)?;

    let inputs: Vec<PathBuf> = files
        .iter()
        .map(|f| normalize(&home.root, f))
        .filter(|p| p.is_file())
        .collect();
    let total = inputs.len();
    let mut results: Vec<TaskResult> = Vec::new();

    for (idx, input) in inputs.iter().enumerate() {
        let base = ((idx as u64 * 99) / total.max(1) as u64) as u32;
        let end = (((idx + 1) as u64 * 99) / total.max(1) as u64) as u32;
        let mut window = Window::new(base, end.saturating_sub(base));
        let out_name = naming::result_filename(input, parsed);
        let out_path = results_dir.join(&out_name);
        if let Err(e) = upscale_to_output(home, input, &out_path, parsed, &mut window, report) {
            return Err(format!("{}: {e}", basename(input)));
        }
        results.push(TaskResult {
            path: path_string(&out_path),
            filename: out_name,
        });
    }

    done_report(report);
    Ok(results)
}

// ---------------------------------------------------------------------------
// run_directory
// ---------------------------------------------------------------------------

/// Upscale every image directly inside input_dir, sorted by file name.
/// Output goes to output_dir when given, else TMP/results/<task_id>/.
/// An empty directory succeeds with no results (legacy behaviour).
pub fn run_directory(
    home: &Home,
    task_id: &str,
    input_dir: &str,
    output_dir: Option<&str>,
    parsed: &ParsedParams,
    report: &ProgressFn,
) -> Result<Vec<TaskResult>, String> {
    report(Stage::Preparing, 1, None, None);

    let input_path = normalize(&home.root, input_dir);
    if !input_path.is_dir() {
        return Err(format!("Input directory not found: {input_dir}"));
    }

    let tmp_dir = home.tmp_dir();
    create_dir(&tmp_dir)?;
    let results_dir = match output_dir {
        Some(raw) => {
            let dir = normalize(&home.root, raw);
            create_dir(&dir)?;
            dir
        }
        None => {
            let dir = naming::results_dir(&tmp_dir, task_id);
            create_dir(&dir)?;
            dir
        }
    };

    let mut names: Vec<String> = Vec::new();
    let entries = fs::read_dir(&input_path)
        .map_err(|e| format!("无法读取输入目录 {}：{e}", input_path.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_image_path(Path::new(&name)) {
            names.push(name);
        }
    }
    names.sort();

    let total = names.len();
    let mut results: Vec<TaskResult> = Vec::new();
    for (idx, name) in names.iter().enumerate() {
        let base = ((idx as u64 * 99) / total.max(1) as u64) as u32;
        let end = (((idx + 1) as u64 * 99) / total.max(1) as u64) as u32;
        let mut window = Window::new(base, end.saturating_sub(base));
        let in_path = input_path.join(name);
        let out_name = naming::result_filename(&in_path, parsed);
        let out_path = results_dir.join(&out_name);
        if let Err(e) = upscale_to_output(home, &in_path, &out_path, parsed, &mut window, report) {
            return Err(format!("{name}: {e}"));
        }
        results.push(TaskResult {
            path: path_string(&out_path),
            filename: out_name,
        });
    }

    done_report(report);
    Ok(results)
}

// ---------------------------------------------------------------------------
// run_video
// ---------------------------------------------------------------------------

/// Lower-case file names of the JPEG/PNG frames directly inside dir, sorted.
fn list_image_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let is_file = entry.path().is_file();
            let name = entry.file_name().to_string_lossy().into_owned();
            let lower = name.to_ascii_lowercase();
            if is_file && (lower.ends_with(".jpg") || lower.ends_with(".jpeg") || lower.ends_with(".png")) {
                names.push(name);
            }
        }
    }
    names.sort();
    names
}

/// Upscale a video to TMP/results/<task_id>/output.<mp4|mov|gif>.
///
/// Picks the single-pass in-process realesrgan filter path when the bundled
/// ffmpeg registers that filter, otherwise the legacy two-pass pipeline.
pub fn run_video(
    home: &Home,
    task_id: &str,
    video: &str,
    parsed: &ParsedParams,
    report: &ProgressFn,
) -> Result<Vec<TaskResult>, String> {
    run_video_with_filter(home, task_id, video, parsed, report, None)
}

/// run_video with an optional override for the realesrgan-filter detection:
/// None = probe ffmpeg (cached), Some(true) = force single pass, Some(false) =
/// force the legacy two-pass pipeline (used by tests without a stub ffmpeg).
#[doc(hidden)]
pub fn run_video_with_filter(
    home: &Home,
    task_id: &str,
    video: &str,
    parsed: &ParsedParams,
    report: &ProgressFn,
    filter_available: Option<bool>,
) -> Result<Vec<TaskResult>, String> {
    report(Stage::Preparing, 1, None, None);

    let abs_video = normalize(&home.root, video);
    if !abs_video.is_file() {
        return Err(format!("Video file not found: {video}"));
    }
    if !is_video_path(&abs_video) {
        return Err(format!("Unsupported video format: {video}"));
    }

    let tmp_dir = home.tmp_dir();
    create_dir(&tmp_dir)?;
    let results_dir = naming::results_dir(&tmp_dir, task_id);
    create_dir(&results_dir)?;
    let output_format = parsed.output_format.clone();
    let output_name = crate::params::video_result_name(&output_format);
    let output_path = naming::video_output_path(&tmp_dir, task_id, &output_format);

    let use_single_pass = filter_available.unwrap_or_else(|| ffmpeg::detect_realesrgan_filter(home));

    if use_single_pass {
        let info = ffmpeg::probe_video_info(home, &abs_video);
        let detected_fps = info.fps;
        let duration = info.duration;

        let target = if parsed.is_dimension() {
            let (Some(src_w), Some(src_h)) = (info.width, info.height) else {
                return Err("Could not probe source video dimensions".to_owned());
            };
            VideoTarget::Dimension {
                src_w,
                src_h,
                target_w: parsed.final_w.unwrap_or(1),
                target_h: parsed.final_h.unwrap_or(1),
                crop: parsed.crop,
            }
        } else {
            VideoTarget::Scale(parsed.target_scale.unwrap_or(2.0))
        };
        let model_path = ffmpeg::model_path_relative(home);
        let chain = ffmpeg::build_video_filter_chain(&parsed.model, &model_path, &target, &output_format);

        report(Stage::UpscalingVideo, 1, None, None);
        ffmpeg::single_pass_video(
            home,
            &abs_video,
            &output_path,
            &chain,
            &output_format,
            detected_fps,
            duration,
            ffmpeg::SINGLE_PASS_TIMEOUT,
            |pct| report(Stage::UpscalingVideo, pct, None, None),
        )?;
        done_report(report);
        return Ok(vec![TaskResult {
            path: path_string(&output_path),
            filename: output_name,
        }]);
    }

    // ---- Legacy two-pass pipeline: extract -> engine -> resize -> merge ----
    let frames_dir = naming::frames_dir(&tmp_dir, task_id);
    let out_frames_dir = naming::out_frames_dir(&tmp_dir, task_id);
    let frames_4x_dir = naming::frames_4x_dir(&tmp_dir, task_id);
    create_dir(&frames_dir)?;
    create_dir(&out_frames_dir)?;

    let legacy = (|| -> Result<(), String> {
        // 1. Extract frames at constant frame rate.
        report(Stage::ExtractingFrames, 2, None, None);
        let detected_fps = ffmpeg::detect_fps(home, &abs_video);
        ffmpeg::extract_frames(home, &abs_video, &frames_dir, detected_fps)?;

        // 2. Enumerate the frames.
        let frame_files = list_image_files(&frames_dir);
        let total_frames = frame_files.len();
        if total_frames == 0 {
            return Err("No frames extracted from video".to_owned());
        }
        let total_u32 = total_frames as u32;

        // 2b. Dimension-mode targets resolved from the first frame (all
        // frames have the same size).
        let mut scale = parsed.target_scale.unwrap_or(2.0);
        let mut video_final_w = 0u32;
        let mut video_final_h = 0u32;
        let mut video_mid_w = 0u32;
        let mut video_mid_h = 0u32;
        let dim_mode = parsed.is_dimension();
        let video_crop = parsed.crop;
        if dim_mode {
            let first_frame = frames_dir.join(&frame_files[0]);
            let (src_w, src_h) = ffmpeg::image_dimensions(&first_frame)?;
            let plan = compute_dimension_from_size(
                src_w,
                src_h,
                parsed.final_w.unwrap_or(1),
                parsed.final_h.unwrap_or(1),
                video_crop,
            );
            video_final_w = plan.final_w;
            video_final_h = plan.final_h;
            video_mid_w = plan.mid_w;
            video_mid_h = plan.mid_h;
            scale = plan.effective_scale;
        }

        // 3. Model-upscale ALL frames (directory batch, live progress).
        report(Stage::UpscalingFrames, 8, Some(0), Some(total_u32));
        engine::upscale_frames(home, &frames_dir, &frames_4x_dir, &parsed.model, total_u32, |done, total| {
            let denom = total.max(1) as f64;
            let pct = (8.0 + (done as f64 / denom) * 62.0).floor() as u32;
            let pct = pct.min(70);
            report(Stage::UpscalingFrames, pct, Some(done), Some(total));
        })
        .map_err(|e| format!("Frame upscale failed: {e}"))?;

        // 4. Resize every 4x frame to the final target.
        report(Stage::ResizingFrames, 70, Some(0), Some(total_u32));
        let model_4x_files = list_image_files(&frames_4x_dir);
        let count_4x = model_4x_files.len();
        let ffmpeg_scale = scale / 4.0;
        for (idx, fname) in model_4x_files.iter().enumerate() {
            let in_frame = frames_4x_dir.join(fname);
            let out_frame = out_frames_dir.join(fname);

            let step: Result<(), String> = if dim_mode {
                if video_crop {
                    // cover: 4x -> mid (fills the box) -> center-crop.
                    let tmp_mid = out_frames_dir.join(format!(".mid_{idx}.png"));
                    let r = ffmpeg::resize(home, &in_frame, &tmp_mid, video_mid_w, video_mid_h)
                        .and_then(|_| ffmpeg::crop(home, &tmp_mid, &out_frame, video_final_w, video_final_h));
                    cleanup_file(&tmp_mid);
                    r
                } else {
                    // contain: exact-size resize.
                    ffmpeg::resize(home, &in_frame, &out_frame, video_final_w, video_final_h)
                }
            } else if (ffmpeg_scale - 1.0).abs() < 0.001 {
                // Target scale is 4x: the model output is already correct.
                fs::copy(&in_frame, &out_frame)
                    .map(|_| ())
                    .map_err(|e| format!("复制帧失败：{e}"))
            } else {
                ffmpeg::resize_by_scale(home, &in_frame, &out_frame, ffmpeg_scale)
            };

            if let Err(e) = step {
                return Err(format!("Frame {} resize failed: {e}", idx + 1));
            }
            if count_4x > 0 {
                let progress = 70 + (((idx + 1) as f64 / count_4x as f64) * 25.0) as u32;
                let progress = progress.min(95);
                report(
                    Stage::ResizingFrames,
                    progress,
                    Some((idx + 1) as u32),
                    Some(total_u32),
                );
            }
        }

        // 5. Merge frames into the output video.
        report(Stage::Merging, 95, None, None);
        cleanup_dir(&frames_4x_dir);
        ffmpeg::merge_frames(home, &abs_video, &out_frames_dir, &output_path, &output_format, detected_fps)?;
        Ok(())
    })();

    // Always remove intermediates, on success and failure alike.
    cleanup_dir(&frames_dir);
    cleanup_dir(&out_frames_dir);
    cleanup_dir(&frames_4x_dir);
    legacy?;

    done_report(report);
    Ok(vec![TaskResult {
        path: path_string(&output_path),
        filename: output_name,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_resolves_relative_and_dot_segments() {
        let base = Path::new(r"D:\app");
        assert_eq!(normalize(base, "test-data/input.jpg"), PathBuf::from(r"D:\app\test-data\input.jpg"));
        assert_eq!(normalize(base, r"D:\x\..\y\.\z.jpg"), PathBuf::from(r"D:\y\z.jpg"));
        assert_eq!(normalize(base, r"C:\other\a.jpg"), PathBuf::from(r"C:\other\a.jpg"));
    }

    #[test]
    fn window_progress_is_monotonic_and_bounded() {
        let emitted = std::sync::Mutex::new(Vec::<(Stage, u32)>::new());
        let report = |stage: Stage, pct: u32, _done: Option<u32>, _total: Option<u32>| {
            emitted.lock().unwrap().push((stage, pct));
        };
        let mut w = Window::new(40, 50);
        w.at(Stage::Upscaling, 0.03, None, None, &report);
        w.at(Stage::Resizing, 0.34, None, None, &report);
        w.at(Stage::Upscaling, 0.0, None, None, &report); // would be lower: clamped
        w.at(Stage::Done, 1.0, None, None, &report);
        let got = emitted.lock().unwrap().clone();
        assert_eq!(got[0], (Stage::Upscaling, 41));
        assert_eq!(got[1], (Stage::Resizing, 57));
        assert_eq!(got[2], (Stage::Upscaling, 57));
        assert_eq!(got[3], (Stage::Done, 90));
    }
}
