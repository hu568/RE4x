//! Native shell integration and startup self-check.
//!
//! Opening results and their containing folders uses the desktop's handler:
//! ShellExecuteW on Windows, xdg-open on Linux/BSD Unix (open on macOS). Saving
//! copies a result to the complete destination path chosen in the native save
//! dialog. All failures come back as readable Chinese Err strings for the
//! InfoBar.
//!
//! There is no standalone upscaler engine anymore: ffmpeg is the only
//! inference path and must carry the in-process realesrgan filter, so the
//! startup self-check verifies the filter instead of an engine executable.

use std::fs;
use std::path::{Path, PathBuf};

#[cfg(windows)]
use std::ffi::OsStr;
#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
#[cfg(windows)]
use windows_sys::Win32::UI::Shell::ShellExecuteW;
#[cfg(windows)]
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

#[cfg(unix)]
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::time::{Duration, Instant};

use crate::api_types::{AppInfo, StartupReport};
use crate::logging;
use crate::params::{IMAGE_EXTENSIONS, IMAGE_FORMATS, VIDEO_EXTENSIONS, VIDEO_FORMATS};
use crate::paths::{self, FFMPEG_EXE_NAME, Home};

/// GitHub repository shown in the About dialog.
pub const REPO_URL: &str = "https://github.com/hu568/RE4x";

/// Metadata and the extension / format lists the TSX UI and the backend share.
pub fn app_info() -> AppInfo {
    AppInfo {
        version: env!("RE4X_VERSION").to_owned(),
        repo_url: REPO_URL.to_owned(),
        log_relative_path: paths::log_relative_path(),
        image_extensions: IMAGE_EXTENSIONS
            .iter()
            .map(|ext| (*ext).to_owned())
            .collect(),
        video_extensions: VIDEO_EXTENSIONS
            .iter()
            .map(|ext| (*ext).to_owned())
            .collect(),
        image_formats: IMAGE_FORMATS.iter().map(|fmt| (*fmt).to_owned()).collect(),
        video_formats: VIDEO_FORMATS.iter().map(|fmt| (*fmt).to_owned()).collect(),
    }
}

/// Path of a bundled tool inside tools/, shown with the platform separator
/// (tools\ffmpeg.exe on Windows, tools/ffmpeg on Unix).
fn relative_tool(file_name: &str) -> String {
    Path::new("tools").join(file_name).display().to_string()
}

/// Check the bundled tools and models without panicking on anything missing.
///
/// issues are fatal, actionable Chinese sentences (empty when ok);
/// warnings are non-fatal remarks such as a model whose .bin is missing while
/// another complete model still works. Missing optional ffprobe is silent.
///
/// ffmpeg is the single inference path: besides the file itself, it must be
/// runnable and register the in-process realesrgan filter. The probe runs the
/// bundled ffmpeg once (through ffmpeg::detect_realesrgan_filter, which caches
/// its answer per path), so call this from a blocking worker, never directly
/// on the UI thread.
pub fn startup_check(home: &Home) -> StartupReport {
    let ffmpeg_present = home.ffmpeg_path().is_file();
    startup_check_with(home, ffmpeg_present, || {
        crate::ffmpeg::detect_realesrgan_filter(home)
    })
}

/// Testable core of [startup_check]: ffmpeg_present tells whether the bundled
/// ffmpeg file exists, and filter_available probes it for the realesrgan
/// filter. The probe closure is called at most once, and only when ffmpeg
/// exists.
fn startup_check_with<F>(home: &Home, ffmpeg_present: bool, filter_available: F) -> StartupReport
where
    F: FnOnce() -> bool,
{
    let mut issues: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let ffmpeg_shown = relative_tool(FFMPEG_EXE_NAME);
    let models_shown = Path::new("tools").join("models").display().to_string();

    if !ffmpeg_present {
        issues.push(format!(
            "缺少 ffmpeg {ffmpeg_shown}。图片放大、缩放、混合与视频处理都依赖它（并需内置 realesrgan 滤镜），请把它放回该位置。"
        ));
    } else if !filter_available() {
        issues.push(format!(
            "当前 ffmpeg（{ffmpeg_shown}）无法运行或缺少内置的 realesrgan 滤镜。图片与视频放大都依赖该滤镜，请使用发行包提供的 ffmpeg，不要替换为未内置滤镜的普通 ffmpeg。"
        ));
    }

    let models_dir = home.models_dir();
    if !models_dir.is_dir() {
        issues.push(format!(
            "缺少模型目录 {models_shown}。请把 Real-ESRGAN 模型的 .param 与 .bin 文件放入该目录。"
        ));
    } else {
        let mut param_count = 0usize;
        let mut complete_count = 0usize;
        let mut missing_bin: Vec<String> = Vec::new();
        match fs::read_dir(&models_dir) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if !path.is_file() {
                        continue;
                    }
                    let file_name = entry.file_name();
                    let Some(name) = file_name.to_str() else {
                        continue;
                    };
                    let Some(stem) = name.strip_suffix(".param") else {
                        continue;
                    };
                    param_count += 1;
                    let bin = models_dir.join(format!("{stem}.bin"));
                    if bin.is_file() {
                        complete_count += 1;
                    } else {
                        missing_bin.push(stem.to_owned());
                    }
                }
            }
            Err(error) => {
                issues.push(format!("无法读取模型目录 {models_shown}：{error}"));
            }
        }
        if param_count == 0 {
            issues.push(format!(
                "未找到可用模型：{models_shown} 中没有 .param 模型文件。请放入至少一个 Real-ESRGAN 模型（.param 与同名 .bin 成对）。"
            ));
        } else if complete_count == 0 {
            issues.push(format!(
                "模型文件不完整：{models_shown} 中的 .param 缺少同名 .bin 文件（{}）。请重新放入完整的模型文件。",
                missing_bin.join("、")
            ));
        } else if !missing_bin.is_empty() {
            warnings.push(format!(
                "以下模型缺少同名 .bin 文件，已忽略：{}。",
                missing_bin.join("、")
            ));
        }
    }

    StartupReport {
        ok: issues.is_empty(),
        issues,
        warnings,
    }
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

// ---------------------------------------------------------------------------
// Windows: ShellExecuteW
// ---------------------------------------------------------------------------

/// NUL-terminated UTF-16 copy of a string for Win32 W APIs.
#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(windows)]
fn shell_failure(code: isize) -> String {
    let reason = match code {
        0 => "系统资源不足",
        2 => "找不到文件",
        3 => "找不到路径",
        5 => "拒绝访问",
        8 => "内存不足",
        26 => "共享冲突",
        27 => "文件关联不完整",
        31 => "没有关联的打开方式",
        32 => "缺少所需的系统组件",
        _ => "系统无法打开该项目",
    };
    format!("{reason}（错误码 {code}）")
}

/// Open target with the system default handler through ShellExecuteW.
#[cfg(windows)]
fn shell_open(target: &Path) -> Result<(), String> {
    let verb = wide("open");
    let file = OsStr::new(target.as_os_str())
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<u16>>();
    let raw = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = raw as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(shell_failure(code))
    }
}

// ---------------------------------------------------------------------------
// Unix: xdg-open (open on macOS)
// ---------------------------------------------------------------------------

/// The desktop opener: xdg-open on Linux/BSD, open on macOS.
#[cfg(unix)]
fn opener_program() -> &'static str {
    if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
const OPENER_HINT: &str = "（请确认已安装 xdg-utils）";
#[cfg(target_os = "macos")]
const OPENER_HINT: &str = "";

/// Run one desktop opener process against target and report failures.
///
/// xdg-open usually exits quickly after delegating to the desktop's default
/// handler (exit code 0 on success, 3/4 on failure). Some handlers keep the
/// opener alive for the lifetime of the opened application, so we wait briefly
/// for an early exit, then treat a still-running opener as delivered and reap
/// it on a helper thread (no zombie). stdin/stdout/stderr are all /dev/null so
/// the opener can never hold the app's pipes or steal its terminal.
///
/// Split from [shell_open] so the Unix process handling can be unit-tested
/// with a script standing in for xdg-open (no desktop needed).
#[cfg(unix)]
fn run_opener(opener: &str, target: &Path) -> Result<(), String> {
    let mut child = Command::new(opener)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("无法启动 {opener}：{error}{OPENER_HINT}"))?;
    let began = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                return Err(match status.code() {
                    Some(code) => format!("{opener} 无法打开该项目（退出码 {code}）"),
                    None => format!("{opener} 无法打开该项目（被信号终止）"),
                });
            }
            Ok(None) => {
                if began.elapsed() >= Duration::from_millis(1500) {
                    // Handed off to a long-lived handler; reap it in background.
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(format!("等待 {opener} 失败：{error}")),
        }
    }
}

/// Hand target to the desktop opener (xdg-open, or open on macOS).
#[cfg(unix)]
fn shell_open(target: &Path) -> Result<(), String> {
    run_opener(opener_program(), target)
}

/// Open a result file (or folder) with its default app.
pub fn open_path(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Err("路径为空。".to_owned());
    }
    if !path.exists() {
        return Err(format!("文件不存在：{}", path.display()));
    }
    let target = absolute(path);
    logging::info("re4x::system", &format!("open_path: {}", target.display()));
    shell_open(&target).map_err(|reason| format!("无法打开该文件：{reason}"))
}

/// Resolve the directory to open for a result path without launching anything.
///
/// An existing directory opens itself. Every other path is treated as a result
/// file, whether or not that file still exists, and opens its existing parent.
fn resolve_open_directory(path: &Path) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty() {
        return Err("路径为空。".to_owned());
    }
    let target = absolute(path);
    if target.is_dir() {
        return Ok(target);
    }
    let Some(parent) = target.parent() else {
        return Err(format!("无法确定所在文件夹：{}", path.display()));
    };
    match fs::metadata(parent) {
        Ok(metadata) if metadata.is_dir() => Ok(parent.to_path_buf()),
        Ok(_) => Err(format!("所在路径不是文件夹：{}", parent.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(format!("所在文件夹不存在：{}", parent.display()))
        }
        Err(error) => Err(format!("无法访问所在文件夹 {}：{error}", parent.display())),
    }
}

/// Open the result's containing folder directly, even if the result was deleted.
///
/// Windows asks the shell to open the folder; Unix hands the folder path to
/// xdg-open, which opens it in the desktop's file manager (Linux file managers
/// have no portable "select this file" verb through xdg-open).
pub fn reveal_path(path: &Path) -> Result<(), String> {
    let directory = resolve_open_directory(path)?;
    logging::info(
        "re4x::system",
        &format!("reveal_path: open {}", directory.display()),
    );
    shell_open(&directory).map_err(|reason| format!("无法打开所在文件夹：{reason}"))
}

/// Copy a result file to the complete destination path chosen by the user.
///
/// The destination parent is created on demand; an existing destination file
/// is overwritten. Saving a file onto itself is a no-op.
pub fn save_result(source: &Path, destination: &Path) -> Result<(), String> {
    if source.as_os_str().is_empty() {
        return Err("源文件路径为空。".to_owned());
    }
    if destination.as_os_str().is_empty() {
        return Err("目标文件路径为空。".to_owned());
    }
    match fs::metadata(source) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Err(format!("源路径不是文件：{}", source.display())),
        Err(_) => return Err(format!("源文件不存在：{}", source.display())),
    }
    if let Ok(meta) = fs::metadata(destination) {
        if meta.is_dir() {
            return Err(format!(
                "目标路径是一个文件夹，请给出完整的文件路径：{}",
                destination.display()
            ));
        }
        if let (Ok(a), Ok(b)) = (fs::canonicalize(source), fs::canonicalize(destination)) {
            if a == b {
                return Ok(());
            }
        }
    }
    if let Some(parent) = destination.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("无法创建目标文件夹 {}：{error}", parent.display()))?;
        }
    }
    fs::copy(source, destination).map_err(|error| format!("保存失败：{error}"))?;
    logging::info(
        "re4x::system",
        &format!(
            "save_result: {} -> {}",
            source.display(),
            destination.display()
        ),
    );
    Ok(())
}

/// Open the log folder in the system file manager.
pub fn open_log_folder(home: &Home) -> Result<(), String> {
    let logs_dir = home.logs_dir();
    fs::create_dir_all(&logs_dir)
        .map_err(|error| format!("无法创建日志文件夹 {}：{error}", logs_dir.display()))?;
    reveal_path(&logs_dir)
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

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn good_models(home: &Home) {
        write_file(&home.models_dir().join("good.param"), b"p");
        write_file(&home.models_dir().join("good.bin"), b"b");
    }

    #[test]
    fn app_info_exposes_shared_lists_and_version() {
        let info = app_info();
        assert_eq!(info.version, env!("RE4X_VERSION"));
        assert_eq!(info.repo_url, REPO_URL);
        assert_eq!(info.log_relative_path, paths::LOG_RELATIVE_PATH);
        #[cfg(windows)]
        assert_eq!(info.log_relative_path, "logs\\sd-enhance.log");
        #[cfg(not(windows))]
        assert_eq!(info.log_relative_path, "logs/sd-enhance.log");
        assert_eq!(info.image_extensions, strings(IMAGE_EXTENSIONS));
        assert_eq!(info.video_extensions, strings(VIDEO_EXTENSIONS));
        assert_eq!(info.image_formats, strings(IMAGE_FORMATS));
        assert_eq!(info.video_formats, strings(VIDEO_FORMATS));
        assert!(info.image_extensions.contains(&".jpg".to_owned()));
        assert!(!info.image_extensions.contains(&".gif".to_owned()));
        assert!(info.video_formats.contains(&"gif".to_owned()));
    }

    #[test]
    fn relative_tool_uses_the_platform_separator() {
        let shown = relative_tool(FFMPEG_EXE_NAME);
        assert_eq!(
            shown,
            Path::new("tools")
                .join(FFMPEG_EXE_NAME)
                .display()
                .to_string()
        );
        assert!(shown.contains(FFMPEG_EXE_NAME));
        #[cfg(windows)]
        assert_eq!(shown, format!("tools\\{FFMPEG_EXE_NAME}"));
        #[cfg(not(windows))]
        assert_eq!(shown, format!("tools/{FFMPEG_EXE_NAME}"));
    }

    #[test]
    fn startup_check_reports_missing_ffmpeg_and_models_without_probing() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::explicit(dir.path());
        let report = startup_check_with(&home, false, || {
            panic!("the filter probe must not run when ffmpeg is missing")
        });
        assert!(!report.ok);
        assert_eq!(
            report.issues.len(),
            2,
            "ffmpeg, models: {:?}",
            report.issues
        );
        assert!(
            report.issues[0].contains(&relative_tool(FFMPEG_EXE_NAME)),
            "{:?}",
            report.issues
        );
        assert!(
            report.issues[1].contains(&Path::new("tools").join("models").display().to_string()),
            "{:?}",
            report.issues
        );
        for issue in &report.issues {
            // Actionable Chinese text, never an absolute install path.
            assert!(!issue.contains(&dir.path().to_string_lossy().to_string()));
            // The standalone engine is gone and must not be requested anymore.
            assert!(!issue.contains("realesrgan-ncnn-vulkan"), "{issue}");
            assert!(!issue.contains("放大引擎"), "{issue}");
        }
        // Missing ffprobe is the normal shipped layout (it is optional): no
        // user-facing warning and no startup InfoBar on a healthy install.
        assert!(!report.warnings.iter().any(|w| w.contains("ffprobe")));
    }

    #[test]
    fn startup_check_accepts_a_complete_layout_when_the_filter_is_available() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::explicit(dir.path());
        write_file(&home.ffmpeg_path(), b"fake ffmpeg");
        good_models(&home);
        let report = startup_check_with(&home, true, || true);
        assert!(report.ok, "issues: {:?}", report.issues);
        assert!(report.issues.is_empty());
        assert!(
            report.warnings.is_empty(),
            "warnings: {:?}",
            report.warnings
        );
        // ffprobe is optional and not shipped; its absence is silent (video
        // probing falls back to ffmpeg) and must not surface a startup warning.
        write_file(&home.ffprobe_path(), b"fake ffprobe");
        let report = startup_check_with(&home, true, || true);
        assert!(report.ok);
        assert!(
            report.warnings.is_empty(),
            "warnings: {:?}",
            report.warnings
        );
    }

    #[test]
    fn startup_check_reports_a_missing_realesrgan_filter_as_an_actionable_issue() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::explicit(dir.path());
        write_file(&home.ffmpeg_path(), b"plain ffmpeg without the filter");
        good_models(&home);
        let mut probed = false;
        let report = startup_check_with(&home, true, || {
            probed = true;
            false
        });
        assert!(probed, "the filter must be probed when ffmpeg exists");
        assert!(!report.ok);
        assert_eq!(report.issues.len(), 1, "issues: {:?}", report.issues);
        let issue = &report.issues[0];
        assert!(issue.contains("realesrgan"), "issue: {issue}");
        assert!(
            issue.contains(&relative_tool(FFMPEG_EXE_NAME)),
            "issue: {issue}"
        );
        assert!(issue.contains("ffmpeg"), "issue: {issue}");
        assert!(
            !issue.contains(&dir.path().to_string_lossy().to_string()),
            "issue must stay relative: {issue}"
        );
        assert!(
            report.warnings.is_empty(),
            "warnings: {:?}",
            report.warnings
        );
    }

    #[test]
    fn startup_check_finds_an_empty_models_dir() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::explicit(dir.path());
        write_file(&home.ffmpeg_path(), b"fake ffmpeg");
        fs::create_dir_all(home.models_dir()).unwrap();
        let report = startup_check_with(&home, true, || true);
        assert!(!report.ok);
        assert!(report.issues.iter().any(|i| i.contains("未找到可用模型")));
    }

    #[test]
    fn startup_check_flags_params_without_bins() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::explicit(dir.path());
        write_file(&home.ffmpeg_path(), b"fake ffmpeg");
        fs::create_dir_all(home.models_dir()).unwrap();
        write_file(&home.models_dir().join("broken.param"), b"p");
        let report = startup_check_with(&home, true, || true);
        assert!(!report.ok);
        assert!(report.issues.iter().any(|i| i.contains("模型文件不完整")));
        assert!(report.issues[0].contains("broken"));
    }

    #[test]
    fn startup_check_warns_about_orphan_params_but_stays_ok() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::explicit(dir.path());
        write_file(&home.ffmpeg_path(), b"fake ffmpeg");
        write_file(&home.ffprobe_path(), b"fake ffprobe");
        write_file(&home.models_dir().join("good.param"), b"p");
        write_file(&home.models_dir().join("good.bin"), b"b");
        write_file(&home.models_dir().join("orphan.param"), b"p");
        let report = startup_check_with(&home, true, || true);
        assert!(report.ok, "issues: {:?}", report.issues);
        assert!(report.warnings.iter().any(|w| w.contains("orphan")));
    }

    /// Unix end-to-end: a real executable script in tools/ffmpeg is spawned by
    /// startup_check and its -filters output decides whether the layout is ok.
    #[cfg(unix)]
    #[test]
    fn startup_check_probes_a_real_ffmpeg_executable() {
        use std::os::unix::fs::PermissionsExt;

        // The real probe spawns a child through the shared process registry;
        // keep it from overlapping process.rs's shutdown_all test.
        let _guard = crate::process::test_spawn_lock();

        fn executable(path: &Path, body: &str) {
            write_file(path, body.as_bytes());
            let mut perms = fs::metadata(path).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(path, perms).unwrap();
        }

        // With the filter registered the complete layout is healthy.
        let dir = tempfile::tempdir().unwrap();
        let home = Home::explicit(dir.path());
        executable(
            &home.ffmpeg_path(),
            "#!/bin/sh\nif [ \"$1\" = \"-hide_banner\" ] && [ \"$2\" = \"-filters\" ]; then\n  echo ' T.. realesrgan         V->V       Upscale using the Real-ESRGAN neural network.'\n  exit 0\nfi\nexit 2\n",
        );
        good_models(&home);
        let report = startup_check(&home);
        assert!(report.ok, "issues: {:?}", report.issues);
        assert!(
            report.warnings.is_empty(),
            "warnings: {:?}",
            report.warnings
        );

        // An ffmpeg without a realesrgan line is rejected. Probe results are
        // cached per ffmpeg path, so use a fresh home for a different script.
        let dir2 = tempfile::tempdir().unwrap();
        let home2 = Home::explicit(dir2.path());
        executable(
            &home2.ffmpeg_path(),
            "#!/bin/sh\nif [ \"$1\" = \"-hide_banner\" ] && [ \"$2\" = \"-filters\" ]; then\n  echo ' T.. scale              V->V       Scale the input video size.'\n  exit 0\nfi\nexit 2\n",
        );
        good_models(&home2);
        let report = startup_check(&home2);
        assert!(!report.ok);
        assert!(
            report.issues.iter().any(|i| i.contains("realesrgan")),
            "{:?}",
            report.issues
        );

        // A file that exists but is not executable cannot be probed either.
        let dir3 = tempfile::tempdir().unwrap();
        let home3 = Home::explicit(dir3.path());
        write_file(&home3.ffmpeg_path(), b"#!/bin/sh\nexit 0\n");
        good_models(&home3);
        let report = startup_check(&home3);
        assert!(!report.ok);
        assert!(
            report.issues.iter().any(|i| i.contains("realesrgan")),
            "{:?}",
            report.issues
        );
    }

    /// Manual integration check against the repository's real tools/ layout
    /// (Windows dev machine):
    /// cargo test --manifest-path app/ext/re4x-native/Cargo.toml --lib startup_check_against_bundled_tools -- --ignored --nocapture
    #[test]
    #[ignore]
    fn startup_check_against_bundled_tools() {
        let _guard = crate::process::test_spawn_lock();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let home = Home::explicit(root);
        let report = startup_check(&home);
        eprintln!("startup_check on real home: {report:?}");
        assert!(report.ok, "issues: {:?}", report.issues);
        assert!(
            report.warnings.is_empty(),
            "warnings: {:?}",
            report.warnings
        );
    }

    #[test]
    fn save_result_creates_parents_and_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("src/result.png");
        write_file(&source, b"new-bytes");
        let destination = dir.path().join("nested/deeper/copy.png");
        save_result(&source, &destination).unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"new-bytes");
        // Overwrite an existing file.
        fs::write(&destination, b"old").unwrap();
        save_result(&source, &destination).unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"new-bytes");
        // Source stays intact.
        assert_eq!(fs::read(&source).unwrap(), b"new-bytes");
    }

    #[test]
    fn save_result_rejects_missing_source_and_directory_destination() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("src.png");
        write_file(&source, b"x");
        let missing = dir.path().join("nope.png");
        let err = save_result(&missing, &dir.path().join("out.png")).unwrap_err();
        assert!(err.contains("源文件不存在"), "err: {err}");
        let err = save_result(&source, dir.path()).unwrap_err();
        assert!(err.contains("文件夹"), "err: {err}");
        let err = save_result(&source, Path::new("")).unwrap_err();
        assert!(err.contains("为空"), "err: {err}");
        // A failed save must not delete the source.
        assert!(source.exists());
    }

    #[test]
    fn save_result_onto_itself_is_a_noop() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("same.png");
        write_file(&source, b"keep-me");
        save_result(&source, &source).unwrap();
        assert_eq!(fs::read(&source).unwrap(), b"keep-me");
    }

    /// Unix opener mechanics without a desktop: a stand-in script receives
    /// the target path, and exit codes / spawn failures become readable Errs.
    #[cfg(unix)]
    #[test]
    fn unix_opener_reports_success_failure_and_the_target_argument() {
        use std::os::unix::fs::PermissionsExt;

        fn fake_opener(dir: &Path, name: &str, body: &str) -> String {
            let path = dir.join(name);
            write_file(&path, body.as_bytes());
            let mut perms = fs::metadata(&path).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&path, perms).unwrap();
            path.to_string_lossy().into_owned()
        }

        let dir = tempfile::tempdir().unwrap();
        let argument_file = dir.path().join("arg.txt");
        let target = dir.path().join("result file.png");
        write_file(&target, b"x");

        let ok_opener = fake_opener(
            dir.path(),
            "fake-xdg-open-ok",
            &format!(
                "#!/bin/sh\nprintf '%s' \"$1\" > '{}'\nexit 0\n",
                argument_file.display()
            ),
        );
        run_opener(&ok_opener, &target).unwrap();
        assert_eq!(
            fs::read_to_string(&argument_file).unwrap(),
            target.to_string_lossy()
        );

        let fail_opener = fake_opener(dir.path(), "fake-xdg-open-fail", "#!/bin/sh\nexit 3\n");
        let err = run_opener(&fail_opener, &target).unwrap_err();
        assert!(err.contains("退出码 3"), "err: {err}");

        let missing = dir
            .path()
            .join("no-such-opener")
            .to_string_lossy()
            .into_owned();
        let err = run_opener(&missing, &target).unwrap_err();
        assert!(err.contains("无法启动"), "err: {err}");
    }

    #[test]
    fn open_rejects_missing_and_empty_paths() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.png");
        assert!(open_path(&missing).unwrap_err().contains("不存在"));
        assert!(open_path(Path::new("")).unwrap_err().contains("为空"));
    }

    #[test]
    fn reveal_directory_for_existing_file_is_its_parent() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nested/result.png");
        write_file(&file, b"result");
        assert_eq!(
            resolve_open_directory(&file).unwrap(),
            dir.path().join("nested")
        );
    }

    #[test]
    fn reveal_directory_for_deleted_file_is_still_its_parent() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("nested");
        fs::create_dir_all(&parent).unwrap();
        let missing_file = parent.join("deleted-result.png");
        assert!(!missing_file.exists());
        assert_eq!(resolve_open_directory(&missing_file).unwrap(), parent);
    }

    #[test]
    fn reveal_directory_for_existing_directory_is_itself() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("nested");
        fs::create_dir_all(&nested).unwrap();
        assert_eq!(resolve_open_directory(&nested).unwrap(), nested);
    }

    #[test]
    fn reveal_directory_rejects_missing_parent() {
        let dir = tempfile::tempdir().unwrap();
        let missing_file = dir.path().join("missing-parent/result.png");
        let err = resolve_open_directory(&missing_file).unwrap_err();
        assert!(err.contains("所在文件夹不存在"), "err: {err}");
    }

    #[test]
    fn reveal_directory_rejects_non_directory_parent() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-directory");
        write_file(&file, b"file");
        let err = resolve_open_directory(&file.join("result.png")).unwrap_err();
        assert!(err.contains("不是文件夹"), "err: {err}");
    }

    #[test]
    fn reveal_directory_rejects_empty_path() {
        let err = resolve_open_directory(Path::new("")).unwrap_err();
        assert!(err.contains("路径为空"), "err: {err}");
    }
}
