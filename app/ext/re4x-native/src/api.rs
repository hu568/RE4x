//! The typed Re4x module TSX imports, plus the process-global state behind it.
//!
//! State lives in one OnceLock<Mutex<AppState>>: the resolved Home, the
//! TaskStore (max 100, evicting the oldest finished task and its result cache)
//! and the set of task ids whose worker thread has not finished yet. Blocking
//! work (disk scans, validation, dialogs, cache clearing, shell calls and the
//! ffmpeg filter self-check) runs on blocking threads; pipeline work runs on
//! plain std threads so it does not occupy the runtime's blocking pool for the
//! whole render.

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread;

use nsh_core::prelude::*;

use crate::api_types::{
    AppInfo, ClearCacheResult, ModelCatalog, ModelInfo, Stage, StartupReport, TaskState,
    TaskStatus, UpscaleParams,
};
use crate::models;
use crate::params::{self, OutputKind, ParsedParams};
use crate::paths::{self, Home};
use crate::pipeline;
use crate::task::TaskStore;
use crate::{cache, dialogs, logging, process, system};

/// Maximum number of tasks kept in the store.
const MAX_TASKS: usize = 100;

/// Error recorded on tasks still unfinished when the app shuts down.
const SHUTDOWN_MESSAGE: &str = "应用正在退出，任务已取消。";

/// One background job: what to run, with inputs already validated.
enum Job {
    Single(String),
    Files(Vec<String>),
    Directory {
        input_dir: String,
        output_dir: Option<String>,
    },
    Video(String),
}

impl Job {
    fn label(&self) -> String {
        match self {
            Job::Single(path) => format!("single image: {path}"),
            Job::Files(files) => format!("file batch: {} file(s)", files.len()),
            Job::Directory {
                input_dir,
                output_dir,
            } => format!(
                "directory: {input_dir} -> {}",
                output_dir.as_deref().unwrap_or("<TMP>")
            ),
            Job::Video(path) => format!("video: {path}"),
        }
    }
}

/// Everything the Re4x module keeps for the lifetime of the process.
struct AppState {
    home: Home,
    tasks: TaskStore,
    /// Ids of tasks whose worker thread has not finished yet.
    active: HashSet<String>,
    /// Set by shutdown(): workers that finish afterwards must not revive tasks.
    shutting_down: bool,
}

impl AppState {
    fn new(home: Home) -> Self {
        AppState {
            home,
            tasks: TaskStore::new(MAX_TASKS),
            active: HashSet::new(),
            shutting_down: false,
        }
    }

    /// Create a tracked task and drop the result caches of evicted tasks.
    fn create_task(&mut self) -> String {
        let task_id = self.tasks.create();
        for old_id in self.tasks.take_evicted() {
            let result_dir = self.home.result_dir(&old_id);
            if result_dir.exists() {
                match fs::remove_dir_all(&result_dir) {
                    Ok(()) => logging::info(
                        "re4x::api",
                        &format!(
                            "evicted task {old_id}; removed result cache {}",
                            result_dir.display()
                        ),
                    ),
                    Err(error) => logging::warn(
                        "re4x::api",
                        &format!(
                            "evicted task {old_id}; could not remove {}: {error}",
                            result_dir.display()
                        ),
                    ),
                }
            }
        }
        self.active.insert(task_id.clone());
        task_id
    }
}

static STATE: OnceLock<Mutex<AppState>> = OnceLock::new();

/// The process-global state, initialized on first use: resolves the home,
/// initializes logging once, creates TMP/ and logs the startup banner. The
/// startup self-check (which probes ffmpeg for the realesrgan filter) is run
/// and logged by Re4x::startup_check on a blocking worker instead, so this
/// lazy initialization stays cheap on the UI thread.
fn state() -> &'static Mutex<AppState> {
    STATE.get_or_init(|| {
        let home = paths::resolve_home();
        bootstrap_process(&home);
        Mutex::new(AppState::new(home))
    })
}

fn bootstrap_process(home: &Home) {
    logging::init(&home.logs_dir());
    logging::info(
        "re4x::api",
        &format!("=== RE4x SD Enhance v{} starting ===", env!("RE4X_VERSION")),
    );
    logging::info("re4x::api", &format!("app root: {}", home.root.display()));
    logging::info(
        "re4x::api",
        &format!("log file: {}", home.log_file().display()),
    );
    if let Err(error) = fs::create_dir_all(home.tmp_dir()) {
        logging::warn(
            "re4x::api",
            &format!("cannot create TMP {}: {error}", home.tmp_dir().display()),
        );
    }
}

/// Write a startup self-check result into the session log.
///
/// Kept separate from bootstrap_process: the check spawns the bundled ffmpeg
/// once to probe for the realesrgan filter, so it must only run from a
/// blocking worker (Re4x::startup_check), never during lazy state creation on
/// the UI thread.
fn log_startup_report(report: &StartupReport) {
    if report.ok {
        logging::info("re4x::api", "startup check: ok");
    } else {
        for issue in &report.issues {
            logging::error("re4x::api", &format!("startup check: {issue}"));
        }
    }
    for warning in &report.warnings {
        logging::warn("re4x::api", &format!("startup check: {warning}"));
    }
}

fn lock_state() -> MutexGuard<'static, AppState> {
    state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn home_snapshot() -> Home {
    lock_state().home.clone()
}

// --- Validation --------------------------------------------------------------

fn ext_label(path: &Path) -> String {
    match path.extension() {
        Some(ext) => format!(".{}", ext.to_string_lossy()),
        None => "（无扩展名）".to_owned(),
    }
}

fn validate_image_file(path: &str) -> Result<(), String> {
    if path.trim().is_empty() {
        return Err("未选择图片文件。".to_owned());
    }
    let candidate = Path::new(path);
    if !candidate.exists() {
        return Err(format!("图片文件不存在：{path}"));
    }
    if !candidate.is_file() {
        return Err(format!("所选路径不是图片文件：{path}"));
    }
    if !params::is_image_path(candidate) {
        return Err(format!(
            "不支持的图片格式：{}（支持：{}）",
            ext_label(candidate),
            params::IMAGE_EXTENSIONS.join(" ")
        ));
    }
    Ok(())
}

fn validate_video_file(path: &str) -> Result<(), String> {
    if path.trim().is_empty() {
        return Err("未选择视频文件。".to_owned());
    }
    let candidate = Path::new(path);
    if !candidate.exists() {
        return Err(format!("视频文件不存在：{path}"));
    }
    if !candidate.is_file() {
        return Err(format!("所选路径不是视频文件：{path}"));
    }
    if !params::is_video_path(candidate) {
        return Err(format!(
            "不支持的视频格式：{}（支持：{}）",
            ext_label(candidate),
            params::VIDEO_EXTENSIONS.join(" ")
        ));
    }
    Ok(())
}

fn validate_single(home: &Home, path: &str, raw: &UpscaleParams) -> Result<ParsedParams, String> {
    validate_image_file(path)?;
    params::validate_params(&home.models_dir(), raw, OutputKind::Image)
}

fn validate_files(
    home: &Home,
    paths: &[String],
    raw: &UpscaleParams,
) -> Result<ParsedParams, String> {
    let files: Vec<&String> = paths
        .iter()
        .filter(|path| !path.trim().is_empty())
        .collect();
    if files.is_empty() {
        return Err("未选择任何图片文件。".to_owned());
    }
    for (index, path) in files.iter().enumerate() {
        if let Err(error) = validate_image_file(path) {
            return Err(if files.len() > 1 {
                format!("第 {} 个文件：{error}", index + 1)
            } else {
                error
            });
        }
    }
    params::validate_params(&home.models_dir(), raw, OutputKind::Image)
}

fn validate_directory(
    home: &Home,
    input_dir: &str,
    output_dir: Option<&str>,
    raw: &UpscaleParams,
) -> Result<(ParsedParams, Option<String>), String> {
    if input_dir.trim().is_empty() {
        return Err("未选择输入目录。".to_owned());
    }
    let input = Path::new(input_dir);
    if !input.exists() {
        return Err(format!("输入目录不存在：{input_dir}"));
    }
    if !input.is_dir() {
        return Err(format!("输入路径不是文件夹：{input_dir}"));
    }
    let normalized_output = output_dir
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    if let Some(output) = &normalized_output {
        let candidate = Path::new(output);
        if candidate.exists() && !candidate.is_dir() {
            return Err(format!("输出路径不是文件夹：{output}"));
        }
    }
    let parsed = params::validate_params(&home.models_dir(), raw, OutputKind::Image)?;
    Ok((parsed, normalized_output))
}

fn validate_video(home: &Home, path: &str, raw: &UpscaleParams) -> Result<ParsedParams, String> {
    validate_video_file(path)?;
    params::validate_params(&home.models_dir(), raw, OutputKind::Video)
}

// --- Task execution ----------------------------------------------------------

/// Accept a validated job: create its task and start its worker thread.
fn enqueue(home: Home, job: Job, parsed: ParsedParams) -> Result<String, String> {
    let task_id = {
        let mut state = lock_state();
        if state.shutting_down {
            return Err("应用正在退出，无法提交新任务。".to_owned());
        }
        state.create_task()
    };
    logging::info(
        "re4x::api",
        &format!("[{task_id}] task accepted: {}", job.label()),
    );
    spawn_job(home, task_id.clone(), job, parsed);
    Ok(task_id)
}

fn spawn_job(home: Home, task_id: String, job: Job, parsed: ParsedParams) {
    let thread_task_id = task_id.clone();
    let spawned = thread::Builder::new()
        .name(format!("re4x-task-{task_id}"))
        .spawn(move || run_job(home, thread_task_id, job, parsed));
    if let Err(error) = spawned {
        logging::error(
            "re4x::api",
            &format!("[{task_id}] could not start worker thread: {error}"),
        );
        let mut state = lock_state();
        state.active.remove(&task_id);
        state
            .tasks
            .fail(&task_id, format!("无法启动后台任务：{error}"));
    }
}

fn run_job(home: Home, task_id: String, job: Job, parsed: ParsedParams) {
    {
        let mut state = lock_state();
        state.tasks.update(&task_id, |task| {
            if task.status == TaskStatus::Queued {
                task.status = TaskStatus::Running;
            }
        });
    }
    logging::info(
        "re4x::api",
        &format!("[{task_id}] task started: {}", job.label()),
    );

    let report =
        |stage: Stage, progress: u32, stage_done: Option<u32>, stage_total: Option<u32>| {
            let mut state = lock_state();
            state
                .tasks
                .set_stage(&task_id, stage, progress, stage_done, stage_total);
        };

    let outcome = match &job {
        Job::Single(input) => pipeline::run_single(&home, &task_id, input, &parsed, &report),
        Job::Files(files) => pipeline::run_files(&home, &task_id, files, &parsed, &report),
        Job::Directory {
            input_dir,
            output_dir,
        } => pipeline::run_directory(
            &home,
            &task_id,
            input_dir,
            output_dir.as_deref(),
            &parsed,
            &report,
        ),
        Job::Video(video) => pipeline::run_video(&home, &task_id, video, &parsed, &report),
    };

    let mut state = lock_state();
    state.active.remove(&task_id);
    if state.shutting_down {
        logging::warn(
            "re4x::api",
            &format!("[{task_id}] worker finished after shutdown; outcome ignored"),
        );
        return;
    }
    match outcome {
        Ok(results) => {
            let count = results.len();
            state.tasks.succeed(&task_id, results);
            logging::info(
                "re4x::api",
                &format!("[{task_id}] task done: {count} result(s)"),
            );
        }
        Err(error) => {
            logging::error("re4x::api", &format!("[{task_id}] task failed: {error}"));
            state.tasks.fail(&task_id, error);
        }
    }
}

/// Shutdown step: flag the state, fail unfinished tasks, kill child process trees.
fn shutdown_now() -> Result<(), String> {
    logging::info("re4x::api", "shutdown requested");
    {
        let mut state = lock_state();
        state.shutting_down = true;
        let active_ids: Vec<String> = state.active.iter().cloned().collect();
        for id in &active_ids {
            let unfinished = state
                .tasks
                .get(id)
                .map(|task| matches!(task.status, TaskStatus::Queued | TaskStatus::Running))
                .unwrap_or(false);
            if unfinished {
                state.tasks.fail(id, SHUTDOWN_MESSAGE);
            }
        }
        logging::info(
            "re4x::api",
            &format!("shutdown: marked {} unfinished task(s)", active_ids.len()),
        );
    }
    // Terminate every child process tree (ffmpeg); this makes blocked pipeline
    // workers return promptly with an error.
    process::shutdown_all();
    logging::info("re4x::api", "shutdown: child processes terminated");
    Ok(())
}

// --- The module exported to TSX ----------------------------------------------

/// The backend the TSX app imports from re4x-native.
#[module]
pub struct Re4x;

#[module]
impl Re4x {
    /// App version, repository link, log path and the accepted extension/format lists.
    pub async fn app_info() -> AppInfo {
        let _ = state();
        system::app_info()
    }

    /// Check the bundled ffmpeg (including its in-process realesrgan filter) and
    /// models; returns actionable Chinese issues. Runs on a blocking worker because
    /// the filter probe spawns the bundled ffmpeg once; the result is also written
    /// to the session log.
    pub async fn startup_check() -> StartupReport {
        let home = home_snapshot();
        match blocking(move || {
            let report = system::startup_check(&home);
            log_startup_report(&report);
            report
        })
        .await
        {
            Ok(report) => report,
            Err(error) => {
                logging::error(
                    "re4x::api",
                    &format!("startup check worker failed: {error}"),
                );
                StartupReport {
                    ok: false,
                    issues: vec![format!("启动检查失败：{error}")],
                    warnings: Vec::new(),
                }
            }
        }
    }

    /// Installed models (from tools/models/*.param) and the model to pre-select.
    pub async fn models() -> ModelCatalog {
        let home = home_snapshot();
        let scanned = blocking(move || {
            let entries = models::list_models(&home.models_dir());
            let default = models::default_model_name(&entries);
            let models: Vec<ModelInfo> = entries.into_iter().map(ModelInfo::from).collect();
            ModelCatalog { models, default }
        })
        .await;
        match scanned {
            Ok(catalog) => catalog,
            Err(error) => {
                logging::error("re4x::api", &format!("models scan worker failed: {error}"));
                ModelCatalog {
                    models: Vec::new(),
                    default: None,
                }
            }
        }
    }

    /// Open the image picker; multiple allows selecting several files. Cancelling resolves to [].
    pub async fn pick_images(multiple: bool) -> Result<Vec<String>, String> {
        dialogs::pick_images(multiple).await
    }

    /// Open the video picker. Resolves to null when cancelled.
    pub async fn pick_video() -> Result<Option<String>, String> {
        dialogs::pick_video().await
    }

    /// Open the folder picker. Resolves to null when cancelled.
    pub async fn pick_directory() -> Result<Option<String>, String> {
        dialogs::pick_directory().await
    }

    /// Open the native save dialog pre-filled with suggestedName. Resolves to null when cancelled.
    pub async fn pick_save_path(suggested_name: String) -> Result<Option<String>, String> {
        dialogs::pick_save_path(suggested_name).await
    }

    /// Validate and enqueue a single-image task. Resolves to the task id.
    pub async fn submit_single(path: String, params: UpscaleParams) -> Result<String, String> {
        blocking(move || {
            let home = home_snapshot();
            let parsed = validate_single(&home, &path, &params)?;
            logging::info(
                "re4x::api",
                &format!("submit_single: {path} params={params:?}"),
            );
            enqueue(home, Job::Single(path), parsed)
        })
        .await
        .map_err(|error| format!("提交任务失败：{error}"))?
    }

    /// Validate and enqueue a multi-file task. Resolves to the task id.
    pub async fn submit_files(paths: Vec<String>, params: UpscaleParams) -> Result<String, String> {
        blocking(move || {
            let home = home_snapshot();
            let files: Vec<String> = paths
                .into_iter()
                .filter(|path| !path.trim().is_empty())
                .collect();
            let parsed = validate_files(&home, &files, &params)?;
            logging::info(
                "re4x::api",
                &format!("submit_files: {} file(s) params={params:?}", files.len()),
            );
            enqueue(home, Job::Files(files), parsed)
        })
        .await
        .map_err(|error| format!("提交任务失败：{error}"))?
    }

    /// Validate and enqueue a directory task. A null outputDir writes under TMP/results.
    pub async fn submit_directory(
        input_dir: String,
        output_dir: Option<String>,
        params: UpscaleParams,
    ) -> Result<String, String> {
        blocking(move || {
            let home = home_snapshot();
            let (parsed, normalized_output) =
                validate_directory(&home, &input_dir, output_dir.as_deref(), &params)?;
            logging::info(
                "re4x::api",
                &format!(
                    "submit_directory: {input_dir} -> {} params={params:?}",
                    normalized_output.as_deref().unwrap_or("<TMP>")
                ),
            );
            enqueue(
                home,
                Job::Directory {
                    input_dir,
                    output_dir: normalized_output,
                },
                parsed,
            )
        })
        .await
        .map_err(|error| format!("提交任务失败：{error}"))?
    }

    /// Validate and enqueue a video task. Resolves to the task id.
    pub async fn submit_video(path: String, params: UpscaleParams) -> Result<String, String> {
        blocking(move || {
            let home = home_snapshot();
            let parsed = validate_video(&home, &path, &params)?;
            logging::info(
                "re4x::api",
                &format!("submit_video: {path} params={params:?}"),
            );
            enqueue(home, Job::Video(path), parsed)
        })
        .await
        .map_err(|error| format!("提交任务失败：{error}"))?
    }

    /// Snapshot of a task by id (null when the id is unknown).
    pub async fn task(task_id: String) -> Result<Option<TaskState>, String> {
        let state = lock_state();
        Ok(state.tasks.get(&task_id))
    }

    /// Clear TMP/; refused with error "tasks-running" while a task is queued or running.
    pub async fn clear_cache() -> ClearCacheResult {
        match blocking(|| {
            let state = lock_state();
            let has_active = state.tasks.has_active();
            // Hold the state lock across check + delete so a submit cannot slip in.
            let result = cache::clear_cache(&state.home.tmp_dir(), has_active);
            logging::info(
                "re4x::api",
                &format!(
                    "clear_cache: success={} freed_bytes={} error={:?}",
                    result.success, result.freed_bytes, result.error
                ),
            );
            result
        })
        .await
        {
            Ok(result) => result,
            Err(error) => ClearCacheResult {
                success: false,
                freed_bytes: 0,
                error: Some(format!("清理缓存失败：{error}")),
            },
        }
    }

    /// Open a result file with the system default app.
    pub async fn open_result(path: String) -> Result<(), String> {
        blocking(move || system::open_path(Path::new(&path)))
            .await
            .map_err(|error| format!("打开结果失败：{error}"))?
    }

    /// Open the folder containing a result (or the result folder itself).
    pub async fn reveal_result(path: String) -> Result<(), String> {
        blocking(move || system::reveal_path(Path::new(&path)))
            .await
            .map_err(|error| format!("打开所在文件夹失败：{error}"))?
    }

    /// Copy a result to the complete destination path (overwriting an existing file).
    pub async fn save_result(source: String, destination: String) -> Result<(), String> {
        blocking(move || system::save_result(Path::new(&source), Path::new(&destination)))
            .await
            .map_err(|error| format!("保存结果失败：{error}"))?
    }

    /// Open the log folder in the system file manager (Explorer / xdg-open).
    pub async fn open_log_folder() -> Result<(), String> {
        let home = home_snapshot();
        blocking(move || system::open_log_folder(&home))
            .await
            .map_err(|error| format!("打开日志文件夹失败：{error}"))?
    }

    /// Stop child process trees and fail unfinished tasks; called when the window closes.
    pub async fn shutdown() -> Result<(), String> {
        blocking(shutdown_now)
            .await
            .map_err(|error| format!("退出清理失败：{error}"))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;

    fn write_file(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let mut file = File::create(path).unwrap();
        file.write_all(bytes).unwrap();
    }

    /// A throwaway home with two complete fake models ("good", "second").
    fn model_home() -> (tempfile::TempDir, Home) {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::explicit(dir.path());
        write_file(&home.models_dir().join("good.param"), b"param");
        write_file(&home.models_dir().join("good.bin"), b"bin");
        write_file(&home.models_dir().join("second.param"), b"param");
        write_file(&home.models_dir().join("second.bin"), b"bin");
        (dir, home)
    }

    fn params(model: &str, format: &str) -> UpscaleParams {
        UpscaleParams {
            model: model.to_owned(),
            second_model: None,
            mix_ratio: 0.5,
            output_format: format.to_owned(),
            scale: Some(2.0),
            width: None,
            height: None,
            crop: false,
        }
    }

    fn sample_assets(home: &Home, dir: &Path) {
        write_file(&dir.join("pic.png"), b"png");
        write_file(&dir.join("pic.TXT"), b"txt");
        write_file(&dir.join("clip.mp4"), b"mp4");
        write_file(&dir.join("clip.txt"), b"txt");
        fs::create_dir_all(dir.join("folder")).unwrap();
        fs::create_dir_all(home.models_dir()).unwrap();
    }

    #[test]
    fn validate_single_rejects_obvious_problems_immediately() {
        let (dir, home) = model_home();
        sample_assets(&home, dir.path());
        let good = params("good", "png");
        let png = dir.path().join("pic.png").to_string_lossy().into_owned();
        let txt = dir.path().join("pic.TXT").to_string_lossy().into_owned();
        let missing = dir
            .path()
            .join("missing.png")
            .to_string_lossy()
            .into_owned();
        let folder = dir.path().join("folder").to_string_lossy().into_owned();

        let err = validate_single(&home, "", &good).unwrap_err();
        assert!(err.contains("未选择图片文件"), "err: {err}");
        let err = validate_single(&home, "   ", &good).unwrap_err();
        assert!(err.contains("未选择图片文件"), "err: {err}");
        let err = validate_single(&home, &missing, &good).unwrap_err();
        assert!(err.contains("图片文件不存在"), "err: {err}");
        let err = validate_single(&home, &txt, &good).unwrap_err();
        assert!(err.contains("不支持的图片格式"), "err: {err}");
        assert!(err.contains(".TXT"), "err: {err}");
        let err = validate_single(&home, &folder, &good).unwrap_err();
        assert!(err.contains("不是图片文件"), "err: {err}");

        let parsed = validate_single(&home, &png, &good).unwrap();
        assert_eq!(parsed.model, "good");
        assert_eq!(parsed.target_scale, Some(2.0));

        // Unknown model and bad scale/format come from validate_params.
        let unknown = params("nope", "png");
        let err = validate_single(&home, &png, &unknown).unwrap_err();
        assert!(err.contains("nope"), "err: {err}");
        let mut bad_scale = params("good", "png");
        bad_scale.scale = Some(9.0);
        assert!(validate_single(&home, &png, &bad_scale).is_err());
        let mut zero_scale = params("good", "png");
        zero_scale.scale = Some(0.05);
        assert!(validate_single(&home, &png, &zero_scale).is_err());
        // GIF is not an image output format.
        assert!(validate_single(&home, &png, &params("good", "gif")).is_err());
        assert!(validate_single(&home, &png, &params("good", "jpeg")).is_err());
        // Dimension mode with zero width fails.
        let mut dim = params("good", "png");
        dim.width = Some(0);
        dim.height = Some(100);
        assert!(validate_single(&home, &png, &dim).is_err());
        // The second model must exist too.
        let mut blend = params("good", "png");
        blend.second_model = Some("ghost".to_owned());
        assert!(validate_single(&home, &png, &blend).is_err());
    }

    #[test]
    fn validate_files_requires_at_least_one_and_checks_every_entry() {
        let (dir, home) = model_home();
        sample_assets(&home, dir.path());
        let good = params("good", "jpg");
        let png = dir.path().join("pic.png").to_string_lossy().into_owned();
        let txt = dir.path().join("pic.TXT").to_string_lossy().into_owned();

        let err = validate_files(&home, &[], &good).unwrap_err();
        assert!(err.contains("未选择任何图片文件"), "err: {err}");
        let err = validate_files(&home, &[String::new(), "  ".to_owned()], &good).unwrap_err();
        assert!(err.contains("未选择任何图片文件"), "err: {err}");

        let parsed = validate_files(&home, &[png.clone(), png.clone()], &good).unwrap();
        assert_eq!(parsed.output_format, "jpg");

        let err = validate_files(&home, &[png.clone(), txt], &good).unwrap_err();
        assert!(err.contains("第 2 个文件"), "err: {err}");
        assert!(err.contains("不支持的图片格式"), "err: {err}");

        let unknown = params("nope", "jpg");
        assert!(validate_files(&home, &[png], &unknown).is_err());
    }

    #[test]
    fn validate_directory_checks_input_and_output() {
        let (dir, home) = model_home();
        sample_assets(&home, dir.path());
        let good = params("good", "png");
        let input = dir.path().join("folder").to_string_lossy().into_owned();
        let file_input = dir.path().join("pic.png").to_string_lossy().into_owned();
        let missing = dir.path().join("nope").to_string_lossy().into_owned();
        let new_output = dir
            .path()
            .join("fresh-output")
            .to_string_lossy()
            .into_owned();
        let file_output = dir.path().join("pic.png").to_string_lossy().into_owned();

        let err = validate_directory(&home, "", None, &good).unwrap_err();
        assert!(err.contains("未选择输入目录"), "err: {err}");
        let err = validate_directory(&home, &missing, None, &good).unwrap_err();
        assert!(err.contains("输入目录不存在"), "err: {err}");
        let err = validate_directory(&home, &file_input, None, &good).unwrap_err();
        assert!(err.contains("不是文件夹"), "err: {err}");
        let err = validate_directory(&home, &input, Some(&file_output), &good).unwrap_err();
        assert!(err.contains("输出路径不是文件夹"), "err: {err}");

        // Output dir may be absent (created by the task later) or blank (-> None).
        let (parsed, out) = validate_directory(&home, &input, Some(&new_output), &good).unwrap();
        assert_eq!(parsed.model, "good");
        assert_eq!(out.as_deref(), Some(new_output.as_str()));
        let (_, out) = validate_directory(&home, &input, None, &good).unwrap();
        assert!(out.is_none());
        let (_, out) = validate_directory(&home, &input, Some("   "), &good).unwrap();
        assert!(out.is_none());

        assert!(validate_directory(&home, &input, None, &params("nope", "png")).is_err());
    }

    #[test]
    fn validate_video_checks_format_and_output_kind() {
        let (dir, home) = model_home();
        sample_assets(&home, dir.path());
        let good = params("good", "mp4");
        let mp4 = dir.path().join("clip.mp4").to_string_lossy().into_owned();
        let png = dir.path().join("pic.png").to_string_lossy().into_owned();
        let txt = dir.path().join("clip.txt").to_string_lossy().into_owned();
        let missing = dir.path().join("nope.mp4").to_string_lossy().into_owned();

        let err = validate_video(&home, "", &good).unwrap_err();
        assert!(err.contains("未选择视频文件"), "err: {err}");
        let err = validate_video(&home, &missing, &good).unwrap_err();
        assert!(err.contains("视频文件不存在"), "err: {err}");
        let err = validate_video(&home, &png, &good).unwrap_err();
        assert!(err.contains("不支持的视频格式"), "err: {err}");
        let err = validate_video(&home, &txt, &good).unwrap_err();
        assert!(err.contains("不支持的视频格式"), "err: {err}");

        let parsed = validate_video(&home, &mp4, &good).unwrap();
        assert_eq!(parsed.output_format, "mp4");
        // Image formats are rejected for videos, video formats for images.
        assert!(validate_video(&home, &mp4, &params("good", "png")).is_err());
        assert!(validate_video(&home, &mp4, &params("good", "gif")).is_ok());
        assert!(validate_single(&home, &png, &params("good", "mp4")).is_err());
    }

    #[test]
    fn create_task_tracks_active_and_cleans_evicted_result_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::explicit(dir.path());
        let mut state = AppState::new(home.clone());
        let mut ids = Vec::new();
        for _ in 0..MAX_TASKS {
            let id = state.create_task();
            write_file(&home.result_dir(&id).join("out.png"), b"x");
            ids.push(id);
        }
        assert_eq!(state.tasks.len(), MAX_TASKS);
        // Finish the first two tasks; their result caches may be evicted later.
        state.tasks.succeed(&ids[0], Vec::new());
        state.tasks.succeed(&ids[1], Vec::new());
        assert!(state.active.contains(&ids[0]));
        assert!(state.tasks.has_active());

        let new_id = state.create_task();
        assert_eq!(state.tasks.len(), MAX_TASKS);
        assert!(
            !home.result_dir(&ids[0]).exists(),
            "oldest finished cache removed"
        );
        assert!(
            home.result_dir(&ids[1]).exists(),
            "second oldest stays for now"
        );
        assert!(
            home.result_dir(&ids[2]).exists(),
            "unfinished task cache kept"
        );
        assert!(state.tasks.get(&ids[0]).is_none());
        assert!(state.tasks.get(&ids[1]).is_some());
        assert!(state.tasks.get(&new_id).is_some());
        assert!(state.active.contains(&new_id));

        // Finishing the second task and creating one more evicts it too.
        state.tasks.succeed(&ids[1], Vec::new());
        let _ = state.create_task();
        assert!(!home.result_dir(&ids[1]).exists());
    }

    #[test]
    fn job_labels_describe_their_inputs() {
        assert!(Job::Single("a.png".into()).label().contains("a.png"));
        assert_eq!(
            Job::Files(vec!["a".into(), "b".into()]).label(),
            "file batch: 2 file(s)"
        );
        assert!(
            Job::Directory {
                input_dir: "in".into(),
                output_dir: None
            }
            .label()
            .contains("<TMP>")
        );
        assert!(
            Job::Directory {
                input_dir: "in".into(),
                output_dir: Some("out".into())
            }
            .label()
            .contains("out")
        );
        assert!(Job::Video("v.mp4".into()).label().contains("v.mp4"));
    }
}
