//! Windows shell integration and startup self-check.
//!
//! Opening results and their containing folders uses ShellExecuteW (the
//! default handler, no console), and saving copies a result to the complete
//! destination path chosen in the native save dialog. All failures come back
//! as readable Chinese Err strings for the InfoBar.

use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::api_types::{AppInfo, StartupReport};
use crate::logging;
use crate::params::{IMAGE_EXTENSIONS, IMAGE_FORMATS, VIDEO_EXTENSIONS, VIDEO_FORMATS};
use crate::paths::{
    self, ENGINE_EXE_NAME, FFMPEG_EXE_NAME, Home,
};

/// GitHub repository shown in the About dialog.
pub const REPO_URL: &str = "https://github.com/hu568/RE4x";

/// Metadata and the extension / format lists the TSX UI and the backend share.
pub fn app_info() -> AppInfo {
    AppInfo {
        version: env!("RE4X_VERSION").to_owned(),
        repo_url: REPO_URL.to_owned(),
        log_relative_path: paths::log_relative_path(),
        image_extensions: IMAGE_EXTENSIONS.iter().map(|ext| (*ext).to_owned()).collect(),
        video_extensions: VIDEO_EXTENSIONS.iter().map(|ext| (*ext).to_owned()).collect(),
        image_formats: IMAGE_FORMATS.iter().map(|fmt| (*fmt).to_owned()).collect(),
        video_formats: VIDEO_FORMATS.iter().map(|fmt| (*fmt).to_owned()).collect(),
    }
}

fn relative_tool(file_name: &str) -> String {
    format!("tools\\{file_name}")
}

/// Check the bundled tools and models without panicking on anything missing.
///
/// issues are fatal, actionable Chinese sentences (empty when ok);
/// warnings are non-fatal remarks such as a model whose .bin is missing while
/// another complete model still works. Missing optional ffprobe is silent.
pub fn startup_check(home: &Home) -> StartupReport {
    let mut issues: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    if !home.engine_path().is_file() {
        issues.push(format!(
            "缺少放大引擎 {}。请重新下载完整发行包，或把引擎文件放回该位置。",
            relative_tool(ENGINE_EXE_NAME)
        ));
    }
    if !home.ffmpeg_path().is_file() {
        issues.push(format!(
            "缺少 ffmpeg {}。图片缩放、混合与视频处理都依赖它，请把它放回该位置。",
            relative_tool(FFMPEG_EXE_NAME)
        ));
    }

    let models_dir = home.models_dir();
    if !models_dir.is_dir() {
        issues.push(
            "缺少模型目录 tools\\models。请把 Real-ESRGAN 模型的 .param 与 .bin 文件放入该目录。"
                .to_owned(),
        );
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
                    let Some(name) = file_name.to_str() else { continue };
                    let Some(stem) = name.strip_suffix(".param") else { continue };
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
                issues.push(format!("无法读取模型目录 tools\\models：{error}"));
            }
        }
        if param_count == 0 {
            issues.push(
                "未找到可用模型：tools\\models 中没有 .param 模型文件。请放入至少一个 Real-ESRGAN 模型（.param 与同名 .bin 成对）。"
                    .to_owned(),
            );
        } else if complete_count == 0 {
            issues.push(format!(
                "模型文件不完整：tools\\models 中的 .param 缺少同名 .bin 文件（{}）。请重新放入完整的模型文件。",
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

/// NUL-terminated UTF-16 copy of a string for Win32 W APIs.
fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain(std::iter::once(0)).collect()
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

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

/// Resolve the directory to open for a result path without launching a shell.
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
        &format!("save_result: {} -> {}", source.display(), destination.display()),
    );
    Ok(())
}

/// Open the log folder in Explorer.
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

    #[test]
    fn app_info_exposes_shared_lists_and_version() {
        let info = app_info();
        assert_eq!(info.version, env!("RE4X_VERSION"));
        assert_eq!(info.repo_url, REPO_URL);
        assert_eq!(info.log_relative_path, "logs\\sd-enhance.log");
        assert_eq!(info.image_extensions, strings(IMAGE_EXTENSIONS));
        assert_eq!(info.video_extensions, strings(VIDEO_EXTENSIONS));
        assert_eq!(info.image_formats, strings(IMAGE_FORMATS));
        assert_eq!(info.video_formats, strings(VIDEO_FORMATS));
        assert!(info.image_extensions.contains(&".jpg".to_owned()));
        assert!(!info.image_extensions.contains(&".gif".to_owned()));
        assert!(info.video_formats.contains(&"gif".to_owned()));
    }

    #[test]
    fn startup_check_reports_every_missing_asset_without_panicking() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::explicit(dir.path());
        let report = startup_check(&home);
        assert!(!report.ok);
        assert_eq!(report.issues.len(), 3, "engine, ffmpeg, models: {:?}", report.issues);
        assert!(report.issues[0].contains("realesrgan-ncnn-vulkan.exe"));
        assert!(report.issues[1].contains("ffmpeg.exe"));
        assert!(report.issues[2].contains("tools\\models"));
        for issue in &report.issues {
            // Actionable Chinese text, never an absolute install path.
            assert!(!issue.contains(&dir.path().to_string_lossy().to_string()));
        }
        // Missing ffprobe is the normal shipped layout (it is optional): no
        // user-facing warning and no startup InfoBar on a healthy install.
        assert!(!report.warnings.iter().any(|w| w.contains("ffprobe")));
    }

    #[test]
    fn startup_check_accepts_a_complete_layout() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::explicit(dir.path());
        write_file(&home.engine_path(), b"exe");
        write_file(&home.ffmpeg_path(), b"exe");
        write_file(&home.models_dir().join("realesrgan-x4plus-anime.param"), b"p");
        write_file(&home.models_dir().join("realesrgan-x4plus-anime.bin"), b"b");
        let report = startup_check(&home);
        assert!(report.ok, "issues: {:?}", report.issues);
        assert!(report.issues.is_empty());
        // ffprobe is optional and not shipped; its absence is silent (video
        // probing falls back to ffmpeg) and must not surface a startup warning.
        assert!(report.warnings.is_empty(), "warnings: {:?}", report.warnings);
        write_file(&home.ffprobe_path(), b"exe");
        let report = startup_check(&home);
        assert!(report.ok);
        assert!(report.warnings.is_empty(), "warnings: {:?}", report.warnings);
    }

    #[test]
    fn startup_check_finds_an_empty_models_dir() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::explicit(dir.path());
        write_file(&home.engine_path(), b"exe");
        write_file(&home.ffmpeg_path(), b"exe");
        fs::create_dir_all(home.models_dir()).unwrap();
        let report = startup_check(&home);
        assert!(!report.ok);
        assert!(report.issues.iter().any(|i| i.contains("未找到可用模型")));
    }

    #[test]
    fn startup_check_flags_params_without_bins() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::explicit(dir.path());
        write_file(&home.engine_path(), b"exe");
        write_file(&home.ffmpeg_path(), b"exe");
        fs::create_dir_all(home.models_dir()).unwrap();
        write_file(&home.models_dir().join("broken.param"), b"p");
        let report = startup_check(&home);
        assert!(!report.ok);
        assert!(report.issues.iter().any(|i| i.contains("模型文件不完整")));
        assert!(report.issues[0].contains("broken"));
    }

    #[test]
    fn startup_check_warns_about_orphan_params_but_stays_ok() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::explicit(dir.path());
        write_file(&home.engine_path(), b"exe");
        write_file(&home.ffmpeg_path(), b"exe");
        write_file(&home.ffprobe_path(), b"exe");
        write_file(&home.models_dir().join("good.param"), b"p");
        write_file(&home.models_dir().join("good.bin"), b"b");
        write_file(&home.models_dir().join("orphan.param"), b"p");
        let report = startup_check(&home);
        assert!(report.ok, "issues: {:?}", report.issues);
        assert!(report.warnings.iter().any(|w| w.contains("orphan")));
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
