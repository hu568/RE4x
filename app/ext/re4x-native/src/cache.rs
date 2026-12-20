//! Temporary-directory cache size and clearing (the `TMP/` helpers).
//!
//! Port of old `_dir_size` and `UpscaleService.clear_cache` with the safety
//! rules from the contract:
//!
//! - `clear_cache(.., has_active = true)` refuses without touching anything.
//! - Otherwise only entries directly inside the given `tmp_dir` are removed;
//!   `tmp_dir` itself is kept (and created if missing).
//! - Symlinks and Windows reparse points (junctions, mount points, ...) are
//!   never followed: their targets are never measured or deleted. Only the
//!   link entry itself is removed.
//! - Locked / undeletable entries are skipped (best effort); the reported
//!   `freed_bytes` is `before - after`, i.e. what was really freed.
//! - `dir_size` sums regular-file sizes only, skipping links/reparse points
//!   and unreadable entries; it returns 0 for a missing path, a link or a
//!   non-directory root.

use std::fs;
use std::path::Path;

use crate::api_types::ClearCacheResult;

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// True for a symlink or any Windows reparse point (directory junction, mount
/// point, ...). The metadata must come from `symlink_metadata` so the link
/// itself is inspected, never its target.
fn is_link_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

/// Total size in bytes of the regular files under *path*.
///
/// Links and reparse points are skipped without following (their targets are
/// not measured), unreadable entries are ignored, and a missing path, a link,
/// or a non-directory returns 0 (mirroring old `os.walk` behaviour).
pub fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if is_link_or_reparse(&meta) || !meta.is_dir() {
        return 0;
    }
    size_dir_contents(path)
}

fn size_dir_contents(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_link_or_reparse(&meta) {
            continue;
        }
        if meta.is_dir() {
            total = total.saturating_add(size_dir_contents(&path));
        } else if meta.is_file() {
            total = total.saturating_add(meta.len());
        }
    }
    total
}

/// Empty the `TMP/` cache folder (single/batch intermediates and result caches).
///
/// Refused while any task is queued/running (`{success: false, freed_bytes: 0,
/// error: Some("tasks-running")}` and nothing is deleted). Otherwise the
/// contents of *tmp_dir* are removed best-effort: real directories are
/// recursed into, links/reparse points are removed as entries without
/// following them, locked files are skipped and counted as still present. The
/// directory itself is kept. `freed_bytes` is `before - after` based on
/// [`dir_size`], so only bytes that actually went away are reported.
pub fn clear_cache(tmp_dir: &Path, has_active: bool) -> ClearCacheResult {
    if has_active {
        return ClearCacheResult {
            success: false,
            freed_bytes: 0,
            error: Some("tasks-running".to_string()),
        };
    }

    // The TMP root itself must never be a link/reparse point: deleting its
    // "contents" would follow it out of TMP. Refuse and leave everything alone.
    if let Ok(meta) = fs::symlink_metadata(tmp_dir) {
        if is_link_or_reparse(&meta) {
            return ClearCacheResult {
                success: false,
                freed_bytes: 0,
                error: Some(format!(
                    "TMP 目录是链接或重解析点，拒绝跟随清理: {}",
                    tmp_dir.display()
                )),
            };
        }
        if !meta.is_dir() {
            return ClearCacheResult {
                success: false,
                freed_bytes: 0,
                error: Some(format!("TMP 路径不是目录: {}", tmp_dir.display())),
            };
        }
    }

    if let Err(error) = fs::create_dir_all(tmp_dir) {
        return ClearCacheResult {
            success: false,
            freed_bytes: 0,
            error: Some(error.to_string()),
        };
    }

    let before = dir_size(tmp_dir);
    let entries = match fs::read_dir(tmp_dir) {
        Ok(entries) => entries,
        Err(error) => {
            return ClearCacheResult {
                success: false,
                freed_bytes: 0,
                error: Some(error.to_string()),
            };
        }
    };
    for entry in entries.flatten() {
        remove_entry(&entry.path());
    }
    let after = dir_size(tmp_dir);
    ClearCacheResult {
        success: true,
        freed_bytes: before.saturating_sub(after),
        error: None,
    }
}

/// Best-effort removal of one entry. Errors (locked files, racing deletes) are
/// ignored so one stubborn file never aborts clearing the rest.
fn remove_entry(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if is_link_or_reparse(&meta) {
        remove_link(path, &meta);
        return;
    }
    if meta.is_dir() {
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                remove_entry(&entry.path());
            }
        }
        // Fails harmlessly when locked children remain.
        let _ = fs::remove_dir(path);
    } else {
        let _ = fs::remove_file(path);
    }
}

/// Remove only the link / reparse-point entry itself, never its target.
fn remove_link(path: &Path, meta: &fs::Metadata) {
    if meta.is_dir() {
        // Directory junction / mount point / directory reparse point.
        if fs::remove_dir(path).is_err() {
            let _ = fs::remove_file(path);
        }
    } else {
        // File symlink or other file reparse point. A Windows directory
        // symlink reports `is_dir() == false` here (its type is symlink), so
        // fall back to RemoveDirectory when DeleteFile refuses it.
        if fs::remove_file(path).is_err() {
            let _ = fs::remove_dir(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tempfile::tempdir;

    fn write_file(path: &Path, bytes: usize) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, vec![0u8; bytes]).unwrap();
    }

    fn make_tmp(parent: &Path) -> PathBuf {
        let tmp = parent.join("TMP");
        fs::create_dir_all(&tmp).unwrap();
        tmp
    }

    #[test]
    fn dir_size_missing_and_non_directory_roots_are_zero() {
        let dir = tempdir().unwrap();
        assert_eq!(dir_size(&dir.path().join("missing")), 0);
        let file = dir.path().join("file.bin");
        write_file(&file, 10);
        // Old `os.walk` on a file yields nothing → 0.
        assert_eq!(dir_size(&file), 0);
        assert_eq!(dir_size(dir.path()), 10);
    }

    #[test]
    fn dir_size_sums_nested_regular_files_and_ignores_empty_dirs() {
        let dir = tempdir().unwrap();
        let tmp = make_tmp(dir.path());
        write_file(&tmp.join("a.bin"), 5);
        write_file(&tmp.join("sub").join("b.bin"), 7);
        write_file(&tmp.join("sub").join("deep").join("c.bin"), 11);
        fs::create_dir_all(tmp.join("empty")).unwrap();
        assert_eq!(dir_size(&tmp), 23);
    }

    #[test]
    fn clear_cache_removes_everything_inside_and_keeps_the_root() {
        let dir = tempdir().unwrap();
        let tmp = make_tmp(dir.path());
        write_file(&tmp.join("a.bin"), 5);
        write_file(&tmp.join("sub").join("b.bin"), 7);
        write_file(&tmp.join("sub").join("deep").join("c.bin"), 11);
        fs::create_dir_all(tmp.join("empty")).unwrap();

        let res = clear_cache(&tmp, false);
        assert_eq!(
            res,
            ClearCacheResult {
                success: true,
                freed_bytes: 23,
                error: None
            }
        );
        assert!(tmp.is_dir(), "the TMP directory itself is kept");
        assert_eq!(fs::read_dir(&tmp).unwrap().count(), 0);
        assert_eq!(dir_size(&tmp), 0);

        // Clearing again on an empty TMP is a successful no-op.
        assert_eq!(
            clear_cache(&tmp, false),
            ClearCacheResult {
                success: true,
                freed_bytes: 0,
                error: None
            }
        );
        assert!(tmp.is_dir());
    }

    #[test]
    fn clear_cache_creates_missing_tmp_dir() {
        let dir = tempdir().unwrap();
        let tmp = dir.path().join("TMP");
        assert!(!tmp.exists());
        let res = clear_cache(&tmp, false);
        assert_eq!(
            res,
            ClearCacheResult {
                success: true,
                freed_bytes: 0,
                error: None
            }
        );
        assert!(tmp.is_dir());
    }

    #[test]
    fn clear_cache_refused_while_tasks_are_active_and_touches_nothing() {
        let dir = tempdir().unwrap();
        let tmp = make_tmp(dir.path());
        write_file(&tmp.join("keep.bin"), 6);
        let res = clear_cache(&tmp, true);
        assert_eq!(
            res,
            ClearCacheResult {
                success: false,
                freed_bytes: 0,
                error: Some("tasks-running".to_string())
            }
        );
        assert!(tmp.join("keep.bin").is_file());
        assert_eq!(dir_size(&tmp), 6);

        // Refusal happens before creating anything either.
        let missing = dir.path().join("NOPE");
        let res = clear_cache(&missing, true);
        assert_eq!(res.error.as_deref(), Some("tasks-running"));
        assert!(!res.success);
        assert_eq!(res.freed_bytes, 0);
        assert!(!missing.exists());
    }

    #[test]
    fn clear_cache_handles_mixed_top_level_entries() {
        let dir = tempdir().unwrap();
        let tmp = make_tmp(dir.path());
        write_file(&tmp.join("one.bin"), 1);
        write_file(&tmp.join("two.bin"), 2);
        write_file(&tmp.join("folder").join("three.bin"), 3);
        fs::create_dir_all(tmp.join("folder").join("empty_inner")).unwrap();
        write_file(&tmp.join("other_folder").join("four.bin"), 4);
        let res = clear_cache(&tmp, false);
        assert_eq!(res.success, true);
        assert_eq!(res.error, None);
        assert_eq!(res.freed_bytes, 10);
        assert_eq!(fs::read_dir(&tmp).unwrap().count(), 0);
        assert_eq!(dir_size(&tmp), 0);
    }

    // ── Symlink / junction safety ───────────────────────────────────────

    #[cfg(windows)]
    fn make_dir_link(target: &Path, link: &Path) -> bool {
        if std::os::windows::fs::symlink_dir(target, link).is_ok() {
            return true;
        }
        // Junctions need no SeCreateSymbolicLinkPrivilege.
        let created = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        matches!(created, Ok(status) if status.success()) && fs::symlink_metadata(link).is_ok()
    }

    #[cfg(not(windows))]
    fn make_dir_link(target: &Path, link: &Path) -> bool {
        std::os::unix::fs::symlink(target, link).is_ok()
    }

    #[cfg(windows)]
    fn make_file_link(target: &Path, link: &Path) -> bool {
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }

    #[cfg(not(windows))]
    fn make_file_link(target: &Path, link: &Path) -> bool {
        std::os::unix::fs::symlink(target, link).is_ok()
    }

    #[test]
    fn clear_cache_does_not_follow_directory_links_or_junctions() {
        let base = tempdir().unwrap();
        let tmp = make_tmp(base.path());
        let outside = base.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        write_file(&tmp.join("normal.bin"), 4);
        write_file(&tmp.join("nested").join("inside.bin"), 2);
        write_file(&outside.join("secret.txt"), 7);
        let link = tmp.join("link_dir");
        if !make_dir_link(&outside, &link) {
            eprintln!("skipping directory-link test: cannot create a link/junction here");
            return;
        }

        // Measuring must not follow the link: only the two real files count,
        // and measuring the link root itself yields 0.
        assert_eq!(dir_size(&tmp), 6);
        assert_eq!(dir_size(&link), 0);

        let res = clear_cache(&tmp, false);
        assert_eq!(
            res,
            ClearCacheResult {
                success: true,
                freed_bytes: 6,
                error: None
            }
        );
        assert!(!tmp.join("normal.bin").exists());
        assert!(!tmp.join("nested").exists());
        assert!(tmp.is_dir());
        // The target and its content are untouched.
        assert!(
            outside.join("secret.txt").is_file(),
            "link target must survive"
        );
        assert_eq!(fs::read(outside.join("secret.txt")).unwrap(), vec![0u8; 7]);
        // Only the link entry itself was removed.
        assert!(
            fs::symlink_metadata(&link).is_err(),
            "link entry should be removed, not followed"
        );
        assert!(fs::read_dir(&tmp).unwrap().next().is_none());
        assert_eq!(dir_size(&tmp), 0);
    }

    #[test]
    fn clear_cache_never_deletes_through_file_symlinks() {
        let base = tempdir().unwrap();
        let tmp = make_tmp(base.path());
        let outside = base.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        let target = outside.join("secret.bin");
        write_file(&target, 9);
        let link = tmp.join("link_file.bin");
        if !make_file_link(&target, &link) {
            eprintln!("skipping file-symlink test: cannot create a file symlink here");
            return;
        }
        // The link target's 9 bytes are not counted through the link.
        assert_eq!(dir_size(&tmp), 0);
        let res = clear_cache(&tmp, false);
        assert_eq!(
            res,
            ClearCacheResult {
                success: true,
                freed_bytes: 0,
                error: None
            }
        );
        assert!(target.is_file(), "file symlink target must survive");
        assert_eq!(fs::read(&target).unwrap().len(), 9);
        assert!(
            fs::symlink_metadata(&link).is_err(),
            "link entry should be removed"
        );
        assert!(fs::read_dir(&tmp).unwrap().next().is_none());
    }

    // ── Locked-file handling (Windows sharing locks) ─────────────────────

    #[cfg(windows)]
    #[test]
    fn locked_file_is_skipped_and_freed_bytes_reflect_reality() {
        use std::fs::OpenOptions;
        use std::os::windows::fs::OpenOptionsExt;
        const SHARE_READ_WRITE_NO_DELETE: u32 = 0x1 | 0x2;

        let dir = tempdir().unwrap();
        let tmp = make_tmp(dir.path());
        write_file(&tmp.join("locked.bin"), 5);
        write_file(&tmp.join("free.bin"), 3);
        let handle = OpenOptions::new()
            .read(true)
            .share_mode(SHARE_READ_WRITE_NO_DELETE)
            .open(tmp.join("locked.bin"))
            .unwrap();

        let res = clear_cache(&tmp, false);
        assert_eq!(res.success, true);
        assert_eq!(res.error, None);
        assert_eq!(
            res.freed_bytes, 3,
            "only free.bin (3 bytes) was actually freed"
        );
        assert!(
            tmp.join("locked.bin").exists(),
            "locked file is skipped, not fatal"
        );
        assert!(!tmp.join("free.bin").exists());
        assert_eq!(dir_size(&tmp), 5);

        // Once the handle is closed the remaining file can be cleared.
        drop(handle);
        let res = clear_cache(&tmp, false);
        assert_eq!(
            res,
            ClearCacheResult {
                success: true,
                freed_bytes: 5,
                error: None
            }
        );
        assert_eq!(dir_size(&tmp), 0);
        assert!(fs::read_dir(&tmp).unwrap().next().is_none());
    }

    #[cfg(windows)]
    #[test]
    fn nested_locked_file_keeps_its_parent_dir_but_other_files_are_cleared() {
        use std::fs::OpenOptions;
        use std::os::windows::fs::OpenOptionsExt;
        const SHARE_READ_WRITE_NO_DELETE: u32 = 0x1 | 0x2;

        let dir = tempdir().unwrap();
        let tmp = make_tmp(dir.path());
        write_file(&tmp.join("top.txt"), 2);
        write_file(&tmp.join("sub").join("locked.bin"), 6);
        write_file(&tmp.join("sub").join("other.txt"), 4);
        let handle = OpenOptions::new()
            .read(true)
            .share_mode(SHARE_READ_WRITE_NO_DELETE)
            .open(tmp.join("sub").join("locked.bin"))
            .unwrap();

        let res = clear_cache(&tmp, false);
        assert_eq!(res.success, true);
        assert_eq!(res.error, None);
        assert_eq!(res.freed_bytes, 6, "top.txt (2) + other.txt (4) were freed");
        assert!(!tmp.join("top.txt").exists());
        assert!(!tmp.join("sub").join("other.txt").exists());
        assert!(tmp.join("sub").join("locked.bin").exists());
        assert!(tmp.join("sub").is_dir(), "dir with a locked child stays");
        assert_eq!(dir_size(&tmp), 6);

        drop(handle);
        let res = clear_cache(&tmp, false);
        assert_eq!(
            res,
            ClearCacheResult {
                success: true,
                freed_bytes: 6,
                error: None
            }
        );
        assert_eq!(fs::read_dir(&tmp).unwrap().count(), 0);
    }

    #[test]
    fn clear_cache_refuses_when_tmp_root_itself_is_a_link_or_junction() {
        let base = tempdir().unwrap();
        let outside = base.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        write_file(&outside.join("secret.txt"), 7);
        let tmp_link = base.path().join("TMP_link");
        if !make_dir_link(&outside, &tmp_link) {
            eprintln!("skipping TMP-root link test: cannot create a link/junction here");
            return;
        }
        let res = clear_cache(&tmp_link, false);
        assert_eq!(res.success, false);
        assert_eq!(res.freed_bytes, 0);
        assert!(res.error.is_some());
        // Nothing was deleted through the root link.
        assert!(outside.join("secret.txt").is_file());
        assert_eq!(fs::read(&outside.join("secret.txt")).unwrap(), vec![0u8; 7]);
        assert!(
            fs::symlink_metadata(&tmp_link).is_ok(),
            "the link entry itself is left in place"
        );
        // Active-task refusal still takes precedence.
        let active = clear_cache(&tmp_link, true);
        assert_eq!(active.error.as_deref(), Some("tasks-running"));
        assert_eq!(active.success, false);
    }

    #[cfg(windows)]
    #[test]
    fn clear_cache_does_not_follow_explicit_windows_junctions() {
        let base = tempdir().unwrap();
        let tmp = make_tmp(base.path());
        let outside = base.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        write_file(&tmp.join("real.bin"), 4);
        write_file(&outside.join("secret.txt"), 7);
        let junction = tmp.join("junction_dir");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&outside)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        if !matches!(status, Ok(s) if s.success()) || fs::symlink_metadata(&junction).is_err() {
            eprintln!("skipping explicit junction test: mklink /J unavailable");
            return;
        }
        // The junction is a reparse point: never measured, never traversed.
        assert_eq!(dir_size(&tmp), 4);
        assert_eq!(dir_size(&junction), 0);
        let res = clear_cache(&tmp, false);
        assert_eq!(
            res,
            ClearCacheResult {
                success: true,
                freed_bytes: 4,
                error: None
            }
        );
        assert!(
            outside.join("secret.txt").is_file(),
            "junction target must survive"
        );
        assert_eq!(fs::read(&outside.join("secret.txt")).unwrap(), vec![0u8; 7]);
        assert!(
            fs::symlink_metadata(&junction).is_err(),
            "junction entry removed"
        );
        assert_eq!(fs::read_dir(&tmp).unwrap().count(), 0);
    }
}
