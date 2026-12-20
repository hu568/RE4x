//! Data types on the `re4x-native` boundary, shared by the Rust core and the TSX UI.
//!
//! Every type here is exported to TypeScript from the Rust signature; the names the
//! interface shows are the camelCase forms of these fields (e.g. `display_name` ->
//! `displayName`). Keep this file in sync with `app/src/backend.ts`.

use nsh_core::prelude::*;

/// App metadata and the extension/format lists the UI and the backend both use.
#[derive(Clone, Debug, PartialEq, JsObject)]
pub struct AppInfo {
    /// The app version, read from `app/nsh.json` at build time.
    pub version: String,
    /// The GitHub repository link shown in the About dialog.
    pub repo_url: String,
    /// Log path relative to the app root, using the native path separator.
    pub log_relative_path: String,
    /// Image file extensions accepted by the file picker, the drop handler and the backend.
    pub image_extensions: Vec<String>,
    /// Video file extensions accepted everywhere.
    pub video_extensions: Vec<String>,
    /// Output formats for image tasks, in the order the selector lists them.
    pub image_formats: Vec<String>,
    /// Output formats for video tasks, in the order the selector lists them.
    pub video_formats: Vec<String>,
}

/// The result of the startup self-check: missing tools/models come back here as
/// actionable sentences instead of crashing the window.
#[derive(Clone, Debug, PartialEq, JsObject)]
pub struct StartupReport {
    /// True when ffmpeg has the embedded realesrgan filter and a model is usable.
    pub ok: bool,
    /// Actionable problems (empty when `ok`).
    pub issues: Vec<String>,
    /// Non-fatal remarks (e.g. an optional ffprobe is absent).
    pub warnings: Vec<String>,
}

/// One installed model, as discovered from `tools/models/*.param`.
#[derive(Clone, Debug, PartialEq, JsObject)]
pub struct ModelInfo {
    /// The base name used by the UI and accepted in params.
    pub name: String,
    /// A human-readable label.
    pub display_name: String,
    /// The maximum scale suffix found among the model's files (defaults to 4).
    pub max_scale: u32,
    /// A short description.
    pub description: String,
}

/// The installed models and the one the UI should pre-select.
#[derive(Clone, Debug, PartialEq, JsObject)]
pub struct ModelCatalog {
    /// Installed models, sorted by base name.
    pub models: Vec<ModelInfo>,
    /// `realesrgan-x4plus-anime` when installed, else the first model, else none.
    pub default: Option<String>,
}

/// Raw upscale parameters the UI sends. Encoding-agnostic until validated against
/// the installed models and the task type (image vs video).
#[derive(Clone, Debug, PartialEq, JsObject)]
pub struct UpscaleParams {
    /// Base model name, e.g. `realesrgan-x4plus-anime`.
    pub model: String,
    /// Optional second model for the blend pipeline.
    pub second_model: Option<String>,
    /// Blend opacity: 0 = model 1 only, 1 = model 2 only.
    pub mix_ratio: f64,
    /// Requested output format: image `png|jpg`, video `mp4|mov|gif`.
    pub output_format: String,
    /// Scale factor (0.1..=8.0) when `width`/`height` are not both set.
    pub scale: Option<f64>,
    /// Target width in pixels (dimension mode).
    pub width: Option<u32>,
    /// Target height in pixels (dimension mode).
    pub height: Option<u32>,
    /// In dimension mode, cover-crop to the target instead of contain-fitting.
    pub crop: bool,
}

/// Lifecycle of one task.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PropEnum)]
pub enum TaskStatus {
    /// Accepted, waiting to start.
    Queued,
    /// Currently working.
    Running,
    /// Finished successfully; `results` lists the output files.
    Succeeded,
    /// Ended with `error`.
    Failed,
}

/// The explicit progress stage of a task (TSX turns it into a Chinese label).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PropEnum)]
pub enum Stage {
    /// Queued and not started yet.
    Queued,
    /// Validating inputs and preparing directories.
    Preparing,
    /// The model is upscaling image(s).
    Upscaling,
    /// ffmpeg is resizing the model output to the target.
    Resizing,
    /// ffmpeg is blending two model outputs.
    Blending,
    /// Reserved for the removed legacy video path (no longer emitted).
    ExtractingFrames,
    /// Reserved for the removed legacy video path (no longer emitted).
    UpscalingFrames,
    /// Reserved for the removed legacy video path (no longer emitted).
    ResizingFrames,
    /// Reserved for the removed legacy video path (no longer emitted).
    Merging,
    /// The single-pass ffmpeg video path is running.
    UpscalingVideo,
    /// Final bookkeeping (cleanup, results assembly).
    Finalizing,
    /// Task completed.
    Done,
}

/// One output file of a task.
#[derive(Clone, Debug, PartialEq, JsObject)]
pub struct TaskResult {
    /// Absolute path of the produced file.
    pub path: String,
    /// The file name (basename) shown on the result card.
    pub filename: String,
}

/// A snapshot of a task, polled by the UI.
#[derive(Clone, Debug, PartialEq, JsObject)]
pub struct TaskState {
    /// The 8-character lowercase hex task id.
    pub id: String,
    /// Lifecycle state.
    pub status: TaskStatus,
    /// Current explicit stage.
    pub stage: Stage,
    /// Overall progress, 0..=100.
    pub progress: u32,
    /// Completed items of the current stage (e.g. frames upscaled), when meaningful.
    pub stage_done: Option<u32>,
    /// Total items of the current stage, when meaningful.
    pub stage_total: Option<u32>,
    /// Produced files; non-empty once succeeded.
    pub results: Vec<TaskResult>,
    /// Failure message when `status` is failed.
    pub error: Option<String>,
}

/// Outcome of clearing the `TMP/` cache.
#[derive(Clone, Debug, PartialEq, JsObject)]
pub struct ClearCacheResult {
    /// True when the cache was cleared.
    pub success: bool,
    /// Bytes freed.
    pub freed_bytes: u64,
    /// `Some("tasks-running")` when a task is active, else a failure message.
    pub error: Option<String>,
}
