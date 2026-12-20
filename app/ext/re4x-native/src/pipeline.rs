//! Blocking job entry points for the four task kinds (filter-only pipeline).
//!
//! Model inference has exactly one path: the in-process realesrgan filter
//! inside the bundled ffmpeg. There is no external engine and no fallback.
//!
//! - every image is upscaled by one ffmpeg command running
//!   realesrgan=model=..:model_path=.. (fixed 4x from the model) followed by
//!   a lanczos scale to the requested target scale / effective dimension;
//! - single images land in TMP/single/out_<32hex>.<ext>;
//! - batch files and directories land in TMP/results/<task_id>/<legacy name>
//!   or, for a directory with an explicit output folder, in that folder;
//! - videos land in TMP/results/<task_id>/output.<fmt> and always run as one
//!   single-pass ffmpeg command with the same realesrgan filter;
//! - optional second model + mix_ratio > 0 upscales twice through the filter
//!   and blends the two staged outputs with ffmpeg before the final adjust.
//!
//! Every entry point first requires an ffmpeg that registers the realesrgan
//! filter (`ffmpeg::require_realesrgan_filter`); when it is missing the task
//! fails with an actionable Chinese error instead of silently degrading.
//!
//! Progress is reported through ProgressFn(stage, progress, stage_done,
//! stage_total). Progress never decreases within one job and reaches
//! Done/100 only right before Ok is returned. Intermediates are removed on
//! success and on failure. On failure the caller (api.rs) keeps the task in
//! Failed with the returned message.

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::api_types::{Stage, TaskResult};
use crate::ffmpeg::{self, VideoTarget};
use crate::naming;
use crate::params::{
    DimensionPlan, ParsedParams, compute_dimension_from_size, is_image_path, is_video_path,
};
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
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    };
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

fn create_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|e| format!("无法创建目录 {}：{e}", path.display()))
}

/// Unique temporary sibling of a final output path. It keeps the target's
/// extension (so ffmpeg still selects the right muxer/encoder from the output
/// name) and lives in the same directory as the target, which makes the final
/// commit a same-volume rename that can replace an existing file atomically.
fn temp_output_path(output: &Path) -> PathBuf {
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = output
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".to_owned());
    let ext = output
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .filter(|e| !e.is_empty());
    let token = naming::random_hex32();
    let name = match ext {
        Some(ext) => format!("{stem}.{token}.part.{ext}"),
        None => format!("{stem}.{token}.part"),
    };
    parent.join(name)
}

/// Publish a fully written temp file at its final output path. Only called
/// after the whole pipeline succeeded, so a failure while replacing cannot
/// disturb a prior result beyond the rename attempt itself. On Windows
/// `fs::rename` maps to MoveFileEx(MOVEFILE_REPLACE_EXISTING) and replaces an
/// existing destination on the same volume; the temp file is removed and an
/// error returned if the replace fails.
fn commit_temp_output(temp: &Path, output: &Path) -> Result<(), String> {
    if let Err(e) = fs::rename(temp, output) {
        cleanup_file(temp);
        return Err(format!("无法写入结果文件 {}：{e}", output.display()));
    }
    Ok(())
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

/// One model pass through the in-process realesrgan filter: a single ffmpeg
/// command upscales the input by the model's fixed 4x and lanczos-rescales the
/// result to target_scale of the source, straight into output (no intermediate
/// PNG). Progress reports Upscaling as the filter starts and Resizing once the
/// rescaled output has been produced. The output is removed on failure.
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
    window.at(Stage::Upscaling, start, None, None, report);
    if let Err(e) = ffmpeg::upscale_image(home, input, output, model, target_scale) {
        cleanup_file(output);
        return Err(format!("Model upscale failed: {e}"));
    }
    window.at(Stage::Resizing, end, None, None, report);
    Ok(())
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

            if let Err(e) = stage_pipeline(
                home,
                input,
                &tmp1,
                &parsed.model,
                target_scale,
                window,
                report,
                0.02,
                0.20,
            ) {
                cleanup_file(&tmp1);
                return Err(e);
            }
            if let Err(e) = stage_pipeline(
                home,
                input,
                &tmp2,
                model2,
                target_scale,
                window,
                report,
                0.24,
                0.42,
            ) {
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

    stage_pipeline(
        home,
        input,
        output,
        &parsed.model,
        target_scale,
        window,
        report,
        0.03,
        0.55,
    )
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
    // Every run writes into a run-unique sibling temp file; `output` is only
    // replaced by a single rename after the entire pipeline (all model passes,
    // blend, and the final crop/resize) succeeds. A failed or timed-out run
    // therefore never deletes a previous result and never leaves a partial
    // output behind: only this run's temp file is removed.
    let final_tmp = temp_output_path(output);

    // Dimension mode needs a staged intermediate because the adjusted result is
    // produced by a second ffmpeg pass; scale mode writes straight into the
    // final temp.
    let staged: Option<PathBuf> = if dim_mode {
        let ext = output
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_else(|| "png".to_owned());
        Some(naming::dim_temp_path(&tmp_dir, &ext))
    } else {
        None
    };
    let stage_target: &Path = staged.as_deref().unwrap_or(&final_tmp);

    if let Err(e) = run_stages(
        home,
        input,
        stage_target,
        parsed,
        target_scale,
        dim_mode,
        window,
        report,
    ) {
        // run_stages/upscale_image already try to remove their own partial
        // output; make sure both the staged file and this run's temp are gone.
        cleanup_file(stage_target);
        cleanup_file(&final_tmp);
        return Err(e);
    }

    let adjust = if let Some(staged_path) = staged.as_deref() {
        let Some(plan) = dim_plan else {
            cleanup_file(staged_path);
            cleanup_file(&final_tmp);
            return Err("internal error: dimension plan missing".to_string());
        };
        window.at(Stage::Resizing, 0.82, None, None, report);
        let adjusted = if parsed.crop {
            // cover: staged already fills the target box -> center-crop the overflow.
            ffmpeg::crop(home, staged_path, &final_tmp, plan.final_w, plan.final_h)
        } else {
            // contain: exact resize to the fit-inside dimensions.
            ffmpeg::resize(home, staged_path, &final_tmp, plan.final_w, plan.final_h)
        };
        cleanup_file(staged_path);
        adjusted
    } else {
        Ok(())
    };

    if let Err(e) = adjust {
        // Only this run's temp file is removed here; a prior result at `output`
        // keeps its bytes untouched.
        cleanup_file(&final_tmp);
        return Err(e);
    }

    commit_temp_output(&final_tmp, output)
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
    // Filter-only: refuse to start without the realesrgan filter (actionable error).
    ffmpeg::require_realesrgan_filter(home)?;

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
    // Filter-only: refuse to start without the realesrgan filter (actionable error).
    ffmpeg::require_realesrgan_filter(home)?;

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
    // Filter-only: refuse to start without the realesrgan filter (actionable error).
    ffmpeg::require_realesrgan_filter(home)?;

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

/// Upscale a video to TMP/results/<task_id>/output.<mp4|mov|gif>.
///
/// The only video path is one single-pass ffmpeg command with the in-process
/// realesrgan filter (scale mode, or dimension contain / cover+crop, and the
/// gif palette chain). There is no extract -> engine -> resize -> merge
/// fallback: when the bundled ffmpeg does not register the filter, the task
/// fails with an actionable error before any directory or output is created.
pub fn run_video(
    home: &Home,
    task_id: &str,
    video: &str,
    parsed: &ParsedParams,
    report: &ProgressFn,
) -> Result<Vec<TaskResult>, String> {
    report(Stage::Preparing, 1, None, None);

    let abs_video = normalize(&home.root, video);
    if !abs_video.is_file() {
        return Err(format!("Video file not found: {video}"));
    }
    if !is_video_path(&abs_video) {
        return Err(format!("Unsupported video format: {video}"));
    }
    // Filter-only: refuse to start without the realesrgan filter (actionable error).
    ffmpeg::require_realesrgan_filter(home)?;

    let tmp_dir = home.tmp_dir();
    create_dir(&tmp_dir)?;
    let results_dir = naming::results_dir(&tmp_dir, task_id);
    create_dir(&results_dir)?;
    let output_format = parsed.output_format.clone();
    let output_name = crate::params::video_result_name(&output_format);
    let output_path = naming::video_output_path(&tmp_dir, task_id, &output_format);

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
    let chain =
        ffmpeg::build_video_filter_chain(&parsed.model, &model_path, &target, &output_format);

    // Render into a run-unique sibling temp first: ffmpeg can leave a partial
    // `output.<fmt>` behind on failure/timeout, so only a complete render is
    // published. A failed run removes just this temp and keeps a previous
    // result's bytes intact.
    let output_tmp = temp_output_path(&output_path);
    report(Stage::UpscalingVideo, 1, None, None);
    let render = ffmpeg::single_pass_video(
        home,
        &abs_video,
        &output_tmp,
        &chain,
        &output_format,
        detected_fps,
        duration,
        ffmpeg::SINGLE_PASS_TIMEOUT,
        |pct| report(Stage::UpscalingVideo, pct, None, None),
    );
    if let Err(e) = render {
        cleanup_file(&output_tmp);
        return Err(e);
    }
    commit_temp_output(&output_tmp, &output_path)?;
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
        let base = Path::new("app-root");
        assert_eq!(
            normalize(base, "test-data/input.jpg"),
            PathBuf::from("app-root")
                .join("test-data")
                .join("input.jpg")
        );
        assert_eq!(
            normalize(base, "x/../y/./z.jpg"),
            PathBuf::from("app-root").join("y").join("z.jpg")
        );
        // A ".." pops the last normal component even when it is the base itself.
        assert_eq!(
            normalize(base, "../outside.jpg"),
            PathBuf::from("outside.jpg")
        );
        // An absolute input is kept verbatim (independent of the base).
        let absolute = std::env::temp_dir().join("re4x-abs").join("a.jpg");
        let raw = absolute.to_string_lossy().into_owned();
        assert_eq!(normalize(base, &raw), absolute);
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

    #[test]
    fn temp_output_is_unique_sibling_with_same_extension() {
        let out = Path::new("root/results/task/photo_x2.png");
        let a = temp_output_path(out);
        let b = temp_output_path(out);
        assert_eq!(a.parent(), out.parent());
        assert_eq!(a.extension().unwrap(), "png");
        assert_ne!(a, b);
        let name = a.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("photo_x2."), "{name}");
        assert!(name.contains(".part."), "{name}");
        // Video extensions are preserved so ffmpeg still picks the right muxer.
        let v = temp_output_path(Path::new("r/output.mov"));
        assert_eq!(v.extension().unwrap(), "mov");
    }

    #[test]
    fn commit_temp_output_replaces_existing_result_and_consumes_temp() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("result.png");
        std::fs::write(&output, b"OLD-RESULT-BYTES").unwrap();
        let temp = temp_output_path(&output);
        std::fs::write(&temp, b"NEW-SUCCESS-BYTES").unwrap();
        commit_temp_output(&temp, &output).unwrap();
        assert_eq!(std::fs::read(&output).unwrap(), b"NEW-SUCCESS-BYTES");
        assert!(
            !temp.exists(),
            "successful commit must rename the temp away"
        );
    }

    #[test]
    fn failed_run_cleanup_keeps_old_result_and_removes_only_temp() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("result.png");
        std::fs::write(&output, b"OLD-RESULT-BYTES").unwrap();
        let temp = temp_output_path(&output);
        std::fs::write(&temp, b"PARTIAL").unwrap();
        // Exactly what upscale_to_output/run_video do on an error.
        cleanup_file(&temp);
        assert_eq!(std::fs::read(&output).unwrap(), b"OLD-RESULT-BYTES");
        assert!(!temp.exists());
    }
}
