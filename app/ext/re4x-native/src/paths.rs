//! Filesystem layout of the RE4x app root ("home").
//!
//! The app root is the directory that holds `tools/`, `TMP/` and `logs/`. In a
//! packaged build that is the directory containing the running executable;
//! `RE4X_HOME` overrides it for development and tests. Everything here is a
//! pure path computation: the getters always return the computed location,
//! whether or not the file exists yet, and callers check existence themselves.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Directory (under the home root) holding the bundled tools (ffmpeg, optional ffprobe) and the models.
pub const TOOLS_DIR_NAME: &str = "tools";
/// Directory (under the home root) holding every intermediate and result cache.
pub const TMP_DIR_NAME: &str = "TMP";
/// Directory (under the home root) holding the active and rotated log files.
pub const LOGS_DIR_NAME: &str = "logs";
/// Name of the active log file inside [`LOGS_DIR_NAME`].
pub const LOG_FILE_NAME: &str = "sd-enhance.log";
/// Log path relative to the app root, as shown in the About dialog.
/// Uses the platform's path separator: logs\sd-enhance.log on Windows,
/// logs/sd-enhance.log on Unix.
#[cfg(windows)]
pub const LOG_RELATIVE_PATH: &str = "logs\\sd-enhance.log";
#[cfg(not(windows))]
pub const LOG_RELATIVE_PATH: &str = "logs/sd-enhance.log";
/// Executable name of the bundled ffmpeg inside tools (ffmpeg.exe on Windows, ffmpeg on Unix).
#[cfg(windows)]
pub const FFMPEG_EXE_NAME: &str = "ffmpeg.exe";
#[cfg(not(windows))]
pub const FFMPEG_EXE_NAME: &str = "ffmpeg";
/// Executable name of the optional ffprobe inside tools; when absent video probing falls back to ffmpeg.
#[cfg(windows)]
pub const FFPROBE_EXE_NAME: &str = "ffprobe.exe";
#[cfg(not(windows))]
pub const FFPROBE_EXE_NAME: &str = "ffprobe";
/// Sub-directory of `tools/` holding the `.param` / `.bin` model pairs.
pub const MODELS_DIR_NAME: &str = "models";
/// Environment variable overriding the app root (development / tests).
pub const RE4X_HOME_ENV: &str = "RE4X_HOME";

/// The resolved application root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Home {
    /// Absolute (or explicitly supplied) root directory of the app.
    pub root: PathBuf,
}

impl Home {
    /// A home rooted at an explicit directory (tests and the API state use this).
    pub fn explicit(root: impl Into<PathBuf>) -> Self {
        Home { root: root.into() }
    }

    /// The root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `<root>/tools`.
    pub fn tools_dir(&self) -> PathBuf {
        self.root.join(TOOLS_DIR_NAME)
    }

    /// `<root>/TMP`.
    pub fn tmp_dir(&self) -> PathBuf {
        self.root.join(TMP_DIR_NAME)
    }

    /// `<root>/logs`.
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join(LOGS_DIR_NAME)
    }

    /// `<root>/logs/sd-enhance.log`.
    pub fn log_file(&self) -> PathBuf {
        self.logs_dir().join(LOG_FILE_NAME)
    }

    /// `<root>/tools/ffmpeg(.exe)` (may not exist; see FFMPEG_EXE_NAME).
    pub fn ffmpeg_path(&self) -> PathBuf {
        self.tools_dir().join(FFMPEG_EXE_NAME)
    }

    /// `<root>/tools/ffprobe(.exe)` (optional; may not exist; see FFPROBE_EXE_NAME).
    pub fn ffprobe_path(&self) -> PathBuf {
        self.tools_dir().join(FFPROBE_EXE_NAME)
    }

    /// `<root>/tools/models`.
    pub fn models_dir(&self) -> PathBuf {
        self.tools_dir().join(MODELS_DIR_NAME)
    }

    /// `<root>/TMP/results` — the parent of all per-task result directories.
    pub fn results_dir(&self) -> PathBuf {
        self.tmp_dir().join("results")
    }

    /// `<root>/TMP/results/<task_id>` — the result cache of one task.
    pub fn result_dir(&self, task_id: &str) -> PathBuf {
        self.results_dir().join(task_id)
    }

    /// `<root>/TMP/single` — the result directory of single-image tasks.
    pub fn single_dir(&self) -> PathBuf {
        self.tmp_dir().join("single")
    }
}

/// The log path relative to the app root, using the platform separator
/// (`logs\sd-enhance.log` on Windows, `logs/sd-enhance.log` on Unix).
pub fn log_relative_path() -> String {
    LOG_RELATIVE_PATH.to_owned()
}

/// Resolve the app root for this process: a non-empty `RE4X_HOME` wins, else
/// the directory containing the current executable.
pub fn resolve_home() -> Home {
    let env_home = std::env::var_os(RE4X_HOME_ENV);
    let exe = std::env::current_exe().ok();
    resolve_home_from(env_home.as_deref(), exe.as_deref())
}

/// Testable core of [`resolve_home`]: `RE4X_HOME` first, then the parent of
/// `exe`, then the current working directory.
pub fn resolve_home_from(env_home: Option<&OsStr>, exe: Option<&Path>) -> Home {
    if let Some(raw) = env_home {
        let text = raw.to_string_lossy();
        let trimmed = text.trim();
        let unquoted = trimmed
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(trimmed);
        if !unquoted.is_empty() {
            return Home::explicit(PathBuf::from(unquoted));
        }
    }
    if let Some(dir) = exe.and_then(Path::parent) {
        if !dir.as_os_str().is_empty() {
            return Home::explicit(dir.to_path_buf());
        }
    }
    match std::env::current_dir() {
        Ok(dir) => Home::explicit(dir),
        Err(_) => Home::explicit(PathBuf::from(".")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn explicit_home_computes_every_location() {
        let root = PathBuf::from("fake-root").join("RE4x");
        let home = Home::explicit(&root);
        assert_eq!(home.root, root);
        assert_eq!(home.tools_dir(), root.join("tools"));
        assert_eq!(home.tmp_dir(), root.join("TMP"));
        assert_eq!(home.logs_dir(), root.join("logs"));
        assert_eq!(home.log_file(), root.join("logs").join("sd-enhance.log"));
        assert_eq!(home.ffmpeg_path(), root.join("tools").join(FFMPEG_EXE_NAME));
        assert_eq!(
            home.ffprobe_path(),
            root.join("tools").join(FFPROBE_EXE_NAME)
        );
        assert_eq!(home.models_dir(), root.join("tools").join("models"));
        assert_eq!(home.results_dir(), root.join("TMP").join("results"));
        assert_eq!(
            home.result_dir("abcd1234"),
            root.join("TMP").join("results").join("abcd1234")
        );
        assert_eq!(home.single_dir(), root.join("TMP").join("single"));
    }

    #[test]
    fn tool_names_follow_the_platform() {
        #[cfg(windows)]
        {
            assert_eq!(FFMPEG_EXE_NAME, "ffmpeg.exe");
            assert_eq!(FFPROBE_EXE_NAME, "ffprobe.exe");
        }
        #[cfg(not(windows))]
        {
            assert_eq!(FFMPEG_EXE_NAME, "ffmpeg");
            assert_eq!(FFPROBE_EXE_NAME, "ffprobe");
        }
        let home = Home::explicit("root");
        assert_eq!(home.ffmpeg_path(), home.tools_dir().join(FFMPEG_EXE_NAME));
        assert_eq!(home.ffprobe_path(), home.tools_dir().join(FFPROBE_EXE_NAME));
    }

    #[test]
    fn env_home_wins_over_executable_directory() {
        let exe = PathBuf::from("apps").join("RE4x").join("re4x");
        let env_dir = PathBuf::from("work").join("re4x-home");
        let env = OsString::from(env_dir.as_os_str());
        let home = resolve_home_from(Some(&env), Some(&exe));
        assert_eq!(home.root, env_dir);
    }

    #[test]
    fn empty_or_blank_env_falls_back_to_executable_directory() {
        let exe = PathBuf::from("apps").join("RE4x").join("re4x");
        let expected = exe.parent().unwrap().to_path_buf();
        assert_eq!(
            resolve_home_from(Some(OsStr::new("")), Some(&exe)).root,
            expected
        );
        assert_eq!(
            resolve_home_from(Some(OsStr::new("   ")), Some(&exe)).root,
            expected
        );
        assert_eq!(resolve_home_from(None, Some(&exe)).root, expected);
    }

    #[test]
    fn quoted_env_home_is_unquoted() {
        let exe = PathBuf::from("apps").join("RE4x").join("re4x");
        let target = PathBuf::from("work").join("re4x home");
        let env = OsString::from(format!("  \"{}\"  ", target.display()));
        let home = resolve_home_from(Some(&env), Some(&exe));
        assert_eq!(home.root, target);
    }

    #[test]
    fn log_relative_path_is_fixed_relative_and_uses_the_platform_separator() {
        let relative = log_relative_path();
        assert_eq!(relative, LOG_RELATIVE_PATH);
        #[cfg(windows)]
        assert_eq!(relative, "logs\\sd-enhance.log");
        #[cfg(not(windows))]
        assert_eq!(relative, "logs/sd-enhance.log");
        assert!(!Path::new(&relative).is_absolute());
    }
}
