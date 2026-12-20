//! Thread-safe append logging with daily rotation.
//!
//! The active log is `<root>/logs/sd-enhance.log` (UTF-8, one line per event):
//! `YYYY-MM-DD HH:MM:SS | LEVEL   | name | message`. When the first line of a
//! new local day is written, the previous day's file is renamed to
//! `sd-enhance.log.YYYY-MM-DD` and only the newest seven rotated files are kept.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use chrono::{DateTime, Local, NaiveDate};

use crate::paths::LOG_FILE_NAME;

/// Number of rotated daily log files kept beside the active one.
pub const KEEP_DAYS: usize = 7;

/// Severity of a log line (rendered as Python logging level names).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    /// Upper-case level name as written into the log.
    pub fn label(self) -> &'static str {
        match self {
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warn => "WARNING",
            Level::Error => "ERROR",
        }
    }
}

/// Format one complete log line (without the trailing newline).
pub fn format_line(now: &DateTime<Local>, level: Level, name: &str, message: &str) -> String {
    let ts = now.format("%Y-%m-%d %H:%M:%S");
    format!("{ts} | {:<7} | {name} | {message}", level.label())
}

/// Path of the rotated log for `date`: `<dir>/sd-enhance.log.YYYY-MM-DD`.
pub fn rotated_path(logs_dir: &Path, date: NaiveDate) -> PathBuf {
    logs_dir.join(format!("{LOG_FILE_NAME}.{}", date.format("%Y-%m-%d")))
}

/// Keep only the newest `keep` rotated logs; returns the files that were removed.
///
/// Only names of the form `sd-enhance.log.YYYY-MM-DD` are considered; the active
/// log and unrelated files are left alone.
pub fn prune_rotations(logs_dir: &Path, keep: usize) -> io::Result<Vec<PathBuf>> {
    let mut rotated: Vec<(NaiveDate, PathBuf)> = Vec::new();
    let entries = match fs::read_dir(logs_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(suffix) = name.strip_prefix(&format!("{LOG_FILE_NAME}.")) else {
            continue;
        };
        let Ok(date) = NaiveDate::parse_from_str(suffix, "%Y-%m-%d") else {
            continue;
        };
        let path = entry.path();
        if path.is_file() {
            rotated.push((date, path));
        }
    }
    rotated.sort_by(|a, b| a.0.cmp(&b.0));
    let mut removed = Vec::new();
    if rotated.len() > keep {
        let excess = rotated.len() - keep;
        for (_, path) in rotated.into_iter().take(excess) {
            if fs::remove_file(&path).is_ok() {
                removed.push(path);
            }
        }
    }
    Ok(removed)
}

/// Move `sd-enhance.log` aside as the rotated log of `date`.
fn rotate_file(logs_dir: &Path, date: NaiveDate) -> io::Result<()> {
    let current = logs_dir.join(LOG_FILE_NAME);
    let rotated = rotated_path(logs_dir, date);
    if rotated.exists() {
        // The destination already exists (a clock that moved backwards, or more
        // than one process): append instead of losing either file.
        let mut src = File::open(&current)?;
        let mut dst = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&rotated)?;
        io::copy(&mut src, &mut dst)?;
        drop(src);
        drop(dst);
        fs::remove_file(&current)?;
        Ok(())
    } else {
        fs::rename(&current, &rotated)
    }
}

/// Rotate when the active log was last written on an earlier local day.
///
/// Returns `true` when a rotation happened. A missing log is not an error.
pub fn rotate_if_needed(logs_dir: &Path, today: NaiveDate) -> io::Result<bool> {
    let current = logs_dir.join(LOG_FILE_NAME);
    let meta = match fs::metadata(&current) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err),
    };
    if !meta.is_file() {
        return Ok(false);
    }
    let modified = meta.modified()?;
    let modified_date = DateTime::<Local>::from(modified).date_naive();
    if modified_date >= today {
        return Ok(false);
    }
    rotate_file(logs_dir, modified_date)?;
    let _ = prune_rotations(logs_dir, KEEP_DAYS);
    Ok(true)
}

/// Append one line to the log in `logs_dir`, rotating first when the day changed.
///
/// `now` is passed in so tests and callers can be deterministic; the global
/// helpers below use the current local time.
pub fn append_at(
    logs_dir: &Path,
    now: &DateTime<Local>,
    level: Level,
    name: &str,
    message: &str,
) -> io::Result<()> {
    fs::create_dir_all(logs_dir)?;
    rotate_if_needed(logs_dir, now.date_naive())?;
    let line = format_line(now, level, name, message);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(logs_dir.join(LOG_FILE_NAME))?;
    file.write_all(line.as_bytes())?;
    file.write_all(b"\n")?;
    file.flush()
}

// --- Process-global logger ---------------------------------------------------

static GLOBAL_DIR: OnceLock<PathBuf> = OnceLock::new();
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// Initialize the process-global logger at `logs_dir` (created on demand).
///
/// Safe to call from every entry point: the first call wins, later calls only
/// return the directory already chosen.
pub fn init(logs_dir: &Path) -> PathBuf {
    let _ = fs::create_dir_all(logs_dir);
    let dir = GLOBAL_DIR.get_or_init(|| logs_dir.to_path_buf()).clone();
    dir
}

/// The directory the global logger writes to, when it has been initialized.
pub fn global_dir() -> Option<&'static Path> {
    GLOBAL_DIR.get().map(|dir| dir.as_path())
}

fn write_global(level: Level, name: &str, message: &str) {
    let Some(dir) = GLOBAL_DIR.get() else {
        return;
    };
    let guard = WRITE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = Local::now();
    let _ = append_at(dir, &now, level, name, message);
    drop(guard);
}

/// Write a log line to an explicit directory (does not require [`init`]).
pub fn log_to(logs_dir: &Path, level: Level, name: &str, message: &str) -> io::Result<()> {
    let guard = WRITE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = Local::now();
    let result = append_at(logs_dir, &now, level, name, message);
    drop(guard);
    result
}

/// Append a `DEBUG` line to the process-global log.
pub fn debug(name: &str, message: &str) {
    write_global(Level::Debug, name, message);
}

/// Append an `INFO` line to the process-global log.
pub fn info(name: &str, message: &str) {
    write_global(Level::Info, name, message);
}

/// Append a `WARNING` line to the process-global log.
pub fn warn(name: &str, message: &str) {
    write_global(Level::Warn, name, message);
}

/// Append an `ERROR` line to the process-global log.
pub fn error(name: &str, message: &str) {
    write_global(Level::Error, name, message);
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};
    use std::fs::FileTimes;

    fn local_at(date: NaiveDate, hour: u32, minute: u32, second: u32) -> DateTime<Local> {
        let naive = date.and_hms_opt(hour, minute, second).expect("valid time");
        match Local.from_local_datetime(&naive) {
            chrono::LocalResult::Single(dt) => dt,
            chrono::LocalResult::Ambiguous(a, _) => a,
            chrono::LocalResult::None => panic!("nonexistent local time in test"),
        }
    }

    #[test]
    fn format_line_matches_python_layout() {
        let now = local_at(NaiveDate::from_ymd_opt(2026, 12, 19).unwrap(), 8, 7, 5);
        let line = format_line(&now, Level::Info, "re4x::api", "hello 世界");
        assert_eq!(
            line,
            "2026-12-19 08:07:05 | INFO    | re4x::api | hello 世界"
        );
        assert!(format_line(&now, Level::Warn, "n", "m").contains("| WARNING |"));
        assert!(format_line(&now, Level::Error, "n", "m").contains("| ERROR   |"));
        assert!(format_line(&now, Level::Debug, "n", "m").contains("| DEBUG   |"));
    }

    #[test]
    fn append_creates_dir_and_writes_utf8_lines() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        let now = local_at(NaiveDate::from_ymd_opt(2026, 12, 19).unwrap(), 10, 0, 0);
        append_at(&logs, &now, Level::Info, "re4x::api", "第一行").unwrap();
        append_at(&logs, &now, Level::Warn, "re4x::media", "second line").unwrap();
        let text = fs::read_to_string(logs.join(LOG_FILE_NAME)).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("| INFO    | re4x::api | 第一行"));
        assert!(lines[1].ends_with("| WARNING | re4x::media | second line"));
        assert!(text.ends_with('\n'));
    }

    fn set_mtime(path: &Path, when: DateTime<Local>) {
        let file = OpenOptions::new().append(true).open(path).unwrap();
        let stamp: std::time::SystemTime = when.into();
        file.set_times(FileTimes::new().set_modified(stamp))
            .unwrap();
    }

    #[test]
    fn rotates_previous_day_and_starts_a_fresh_log() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        let today = NaiveDate::from_ymd_opt(2026, 12, 19).unwrap();
        let yesterday = today - Duration::days(1);
        append_at(
            &logs,
            &local_at(yesterday, 23, 59, 0),
            Level::Info,
            "n",
            "old",
        )
        .unwrap();
        set_mtime(&logs.join(LOG_FILE_NAME), local_at(yesterday, 23, 59, 0));
        assert!(rotate_if_needed(&logs, today).unwrap());
        assert!(!logs.join(LOG_FILE_NAME).exists());
        let rotated = rotated_path(&logs, yesterday);
        assert_eq!(fs::read_to_string(&rotated).unwrap().lines().count(), 1);
        // A fresh write creates the new active log and does not rotate again.
        append_at(&logs, &local_at(today, 0, 0, 5), Level::Info, "n", "new").unwrap();
        assert!(logs.join(LOG_FILE_NAME).exists());
        assert!(!rotate_if_needed(&logs, today).unwrap());
        assert!(
            fs::read_to_string(logs.join(LOG_FILE_NAME))
                .unwrap()
                .contains("| new")
        );
    }

    #[test]
    fn does_not_rotate_same_day_or_future_mtime() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        let today = NaiveDate::from_ymd_opt(2026, 12, 19).unwrap();
        append_at(&logs, &local_at(today, 0, 0, 1), Level::Info, "n", "x").unwrap();
        set_mtime(&logs.join(LOG_FILE_NAME), local_at(today, 0, 0, 1));
        assert!(!rotate_if_needed(&logs, today).unwrap());
        assert!(logs.join(LOG_FILE_NAME).exists());
        // Missing log directory/file is not an error.
        assert!(!rotate_if_needed(&dir.path().join("missing"), today).unwrap());
    }

    #[test]
    fn prune_keeps_only_newest_seven_rotations() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        fs::create_dir_all(&logs).unwrap();
        for day in 1..=10u32 {
            let date = NaiveDate::from_ymd_opt(2026, 1, day).unwrap();
            fs::write(rotated_path(&logs, date), b"x").unwrap();
        }
        fs::write(logs.join(LOG_FILE_NAME), b"active").unwrap();
        fs::write(logs.join("sd-enhance.log.notes"), b"other").unwrap();
        fs::write(logs.join("unrelated.log.2026-01-01"), b"other").unwrap();
        let removed = prune_rotations(&logs, 7).unwrap();
        assert_eq!(removed.len(), 3);
        for day in 1..=3u32 {
            let date = NaiveDate::from_ymd_opt(2026, 1, day).unwrap();
            assert!(!rotated_path(&logs, date).exists());
        }
        for day in 4..=10u32 {
            let date = NaiveDate::from_ymd_opt(2026, 1, day).unwrap();
            assert!(rotated_path(&logs, date).exists());
        }
        assert!(logs.join(LOG_FILE_NAME).exists());
        assert!(logs.join("sd-enhance.log.notes").exists());
        assert!(logs.join("unrelated.log.2026-01-01").exists());
        // Pruning again removes nothing.
        assert!(prune_rotations(&logs, 7).unwrap().is_empty());
    }

    #[test]
    fn rotation_also_prunes_old_backups() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        fs::create_dir_all(&logs).unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 2, 20).unwrap();
        let yesterday = today - Duration::days(1);
        for offset in 2..=9i64 {
            let date = yesterday - Duration::days(offset);
            fs::write(rotated_path(&logs, date), b"old").unwrap();
        }
        fs::write(logs.join(LOG_FILE_NAME), b"current").unwrap();
        set_mtime(&logs.join(LOG_FILE_NAME), local_at(yesterday, 12, 0, 0));
        assert!(rotate_if_needed(&logs, today).unwrap());
        // The rotated file for yesterday + 7 newest earlier ones => 8 > 7, oldest dropped.
        assert!(rotated_path(&logs, yesterday).exists());
        let oldest = yesterday - Duration::days(9);
        assert!(!rotated_path(&logs, oldest).exists());
        assert_eq!(prune_rotations(&logs, 7).unwrap().len(), 0);
    }

    #[test]
    fn log_to_writes_explicit_directory() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        log_to(&logs, Level::Error, "re4x::test", "boom").unwrap();
        let text = fs::read_to_string(logs.join(LOG_FILE_NAME)).unwrap();
        assert!(text.contains("| ERROR   | re4x::test | boom"));
    }
}
