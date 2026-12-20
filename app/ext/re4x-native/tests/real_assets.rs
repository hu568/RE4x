//! Real-asset integration tests for the filter-only media pipeline.
//!
//! No mocks and no silent skips: every test asserts that the bundled tools and
//! sample assets exist, and fails loudly when they are missing. Each test gets
//! its own temporary "home" directory whose tools/ entry is linked to the
//! repository tools/ folder (a junction on Windows, a directory symlink on
//! Unix), so TMP and every intermediate/result live under the system temp
//! directory and never pollute the repository. Real ffmpeg processes (with the
//! in-process realesrgan filter) are used throughout; outputs are verified
//! with ffmpeg probes and header reads.
//!
//! There is no external realesrgan-ncnn-vulkan engine and no two-pass video
//! fallback any more: every image and video test exercises the single
//! realesrgan filter path, and a missing filter is asserted to fail with an
//! actionable error.

use std::fs;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::{Command, Stdio};
use std::sync::{Arc, Barrier, Mutex, MutexGuard};
use std::time::Duration;

use re4x_native::api_types::{Stage, UpscaleParams};
use re4x_native::ffmpeg;
use re4x_native::params::{OutputKind, ParsedParams, validate_params};
use re4x_native::paths::Home;
use re4x_native::pipeline;
use re4x_native::process;

/// Real ffmpeg / Vulkan filter runs are serialised inside the test binary so
/// they do not fight over the GPU (the lib unit tests do not spawn real
/// inference, so they cannot interfere).
fn serial() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn repo_root() -> PathBuf {
    // CARGO_MANIFEST_DIR = <repo>/app/ext/re4x-native
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("ext dir")
        .parent()
        .expect("app dir")
        .parent()
        .expect("repository root")
        .to_path_buf()
}

/// Temporary app root with <tmp>/tools linked to the repository tools/.
/// TMP/ and all outputs land in the temp directory. Drop removes the link
/// and lets TempDir remove everything else.
struct TestHome {
    dir: tempfile::TempDir,
    home: Home,
    tools_link: PathBuf,
    input1: PathBuf,
    input2: PathBuf,
    source_video: PathBuf,
}

impl TestHome {
    fn new() -> Self {
        let repo = repo_root();
        let repo_home = Home::explicit(&repo);
        let tools = repo_home.tools_dir();
        let ffmpeg = repo_home.ffmpeg_path();

        // Fail loudly (never skip) when a required real asset is missing.
        // The standalone realesrgan-ncnn-vulkan engine is NOT required: the
        // in-process realesrgan filter is the only inference path.
        let required = [
            ffmpeg.clone(),
            tools.join("models").join("realesrgan-x4plus-anime.param"),
            tools.join("models").join("realesrgan-x4plus-anime.bin"),
            tools.join("models").join("realesr-animevideov3-x4.param"),
            tools.join("models").join("realesr-animevideov3-x4.bin"),
        ];
        for path in &required {
            assert!(
                path.is_file(),
                "required real asset is missing: {}",
                path.display()
            );
        }
        assert!(
            ffmpeg::detect_realesrgan_filter(&repo_home),
            "the bundled ffmpeg must register the in-process realesrgan filter: {}",
            ffmpeg.display()
        );

        let input1 = repo.join("test-data").join("input.jpg");
        let input2 = repo.join("test-data").join("input2.jpg");
        let source_video = repo.join("test-data").join("onepiece_demo.mp4");
        for path in [&input1, &input2, &source_video] {
            assert!(
                path.is_file(),
                "required test-data asset is missing: {}",
                path.display()
            );
        }

        let dir = tempfile::tempdir().expect("create temp home");
        let tools_link = dir.path().join("tools");
        #[cfg(windows)]
        {
            let status = Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&tools_link)
                .arg(&tools)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("run cmd mklink /J");
            assert!(
                status.success(),
                "could not create tools junction {} -> {}",
                tools_link.display(),
                tools.display()
            );
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&tools, &tools_link)
                .expect("create tools directory symlink");
        }

        let home = Home::explicit(dir.path());
        assert!(
            home.ffmpeg_path().is_file(),
            "tools link does not resolve to the bundled ffmpeg ({})",
            home.ffmpeg_path().display()
        );
        assert!(
            home.models_dir()
                .join("realesrgan-x4plus-anime.param")
                .is_file(),
            "tools link does not resolve to the models directory"
        );
        TestHome {
            dir,
            home,
            tools_link,
            input1,
            input2,
            source_video,
        }
    }
}

impl Drop for TestHome {
    fn drop(&mut self) {
        // Remove only the link itself; the repository tools/ must stay.
        #[cfg(windows)]
        {
            if self.tools_link.exists() {
                let _ = Command::new("cmd")
                    .args(["/C", "rmdir"])
                    .arg(&self.tools_link)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
        #[cfg(unix)]
        {
            let _ = fs::remove_file(&self.tools_link);
        }
    }
}

/// Removes a linked directory (junction on Windows, symlink on Unix) on drop,
/// before the owning TempDir is cleaned up, so the repository asset survives.
struct LinkGuard(PathBuf);

impl Drop for LinkGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            if self.0.exists() {
                let _ = Command::new("cmd")
                    .args(["/C", "rmdir"])
                    .arg(&self.0)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
        #[cfg(unix)]
        {
            let _ = fs::remove_file(&self.0);
        }
    }
}

// ---------------------------------------------------------------------------
// Embedded input fixtures (self-contained; no Python/external tool needed)
// ---------------------------------------------------------------------------

// alpha.png: 32x16 RGBA, four 8px vertical bands with alpha [255, 0, 128, 64]
// and distinct RGB per band (centres at x=4,12,20,28 / y=8).
// alpha_lossy.webp: the same image as lossy RGBA WebP (decodes as yuva420p).
// alpha_lossless.webp: the same image as lossless RGBA WebP (decodes as argb).
// small.png: 16x12 RGB gradient (cheap input for concurrency tests).
// probe.tiff: 24x18 RGB classic little-endian TIFF.
// multi.tiff: two-page classic TIFF; first page 20x12, second page 40x30.
const FIXTURE_ALPHA_PNG_B64: &str = concat!(
    "iVBORw0KGgoAAAANSUhEUgAAACAAAAAQCAYAAAB3AH1ZAAAAQElEQVR4nGN8piHynwEP0FugwYhPnqtuQQM++Us9TgfwyTMxDDBg",
    "GnUAw2gUDDBgGnUAw2gUDDBgGnUAw0iPAgB/igdAAtZQgAAAAABJRU5ErkJggg==",
);

const FIXTURE_ALPHA_WEBP_LOSSY_B64: &str = concat!(
    "UklGRpAAAABXRUJQVlA4WAoAAAAQAAAAHwAADwAAQUxQSBwAAAABHyAQSPFomR0REYMw22iSk5zkEdw/ov+xQekvVlA4IE4AAACQ",
    "AwCdASogABAAAMASJaACdMoRwN4B+AH7Af2DkAuwH7AATH4AAP7uH//+sJb/7uZX25j1//Bf59y/mHY3//y0gSQLRxpmqwWcgdQA",
    "AAA=",
);

const FIXTURE_ALPHA_WEBP_LOSSLESS_B64: &str = concat!(
    "UklGRkYAAABXRUJQVlA4TDkAAAAvH8ADEB8gECDkCFSlWEhAyMb4v8gOIQEhy/5PsU0gQEjjP0oAeK/VgjDbaJKTnOQR3D+i/6Gw",
    "1S8A",
);

const FIXTURE_SMALL_PNG_B64: &str = concat!(
    "iVBORw0KGgoAAAANSUhEUgAAABAAAAAMCAIAAADkharWAAAAIElEQVR4nGPkEtHgY2AjHrEwCLExMJCAWEY1MIyMUAIAoC4Ghuql",
    "Xo8AAAAASUVORK5CYII=",
);

const FIXTURE_TIFF_B64: &str = concat!(
    "SUkqAAgAAAAKAAABBAABAAAAGAAAAAEBBAABAAAAEgAAAAIBAwADAAAAhgAAAAMBAwABAAAAAQAAAAYBAwABAAAAAgAAABEBBAAB",
    "AAAAjAAAABUBAwABAAAAAwAAABYBBAABAAAAEgAAABcBBAABAAAAEAUAABwBAwABAAAAAQAAAAAAAAAIAAgACAAKFB4TFCEcFCQl",
    "FCcuFCo3FC1AFDBJFDNSFDZbFDlkFDxtFD92FEJ/FEWIFEiRFEuaFE6jFFGsFFS1FFe+FFrHFF3QFGDZFGMKHyATHyMcHyYlHyku",
    "Hyw3Hy9AHzJJHzVSHzhbHztkHz5tH0F2H0R/H0eIH0qRH02aH1CjH1OsH1a1H1m+H1zHH1/QH2LZH2UKKiITKiUcKiglKisuKi43",
    "KjFAKjRJKjdSKjpbKj1kKkBtKkN2KkZ/KkmIKkyRKk+aKlKjKlWsKli1Klu+Kl7HKmHQKmTZKmcKNSQTNSccNSolNS0uNTA3NTNA",
    "NTZJNTlSNTxbNT9kNUJtNUV2NUh/NUuINU6RNVGaNVSjNVesNVq1NV2+NWDHNWPQNWbZNWkKQCYTQCkcQCwlQC8uQDI3QDVAQDhJ",
    "QDtSQD5bQEFkQERtQEd2QEp/QE2IQFCRQFOaQFajQFmsQFy1QF++QGLHQGXQQGjZQGsKSygTSyscSy4lSzEuSzQ3SzdASzpJSz1S",
    "S0BbS0NkS0ZtS0l2S0x/S0+IS1KRS1WaS1ijS1usS161S2G+S2THS2fQS2rZS20KVioTVi0cVjAlVjMuVjY3VjlAVjxJVj9SVkJb",
    "VkVkVkhtVkt2Vk5/VlGIVlSRVleaVlqjVl2sVmC1VmO+VmbHVmnQVmzZVm8KYSwTYS8cYTIlYTUuYTg3YTtAYT5JYUFSYURbYUdk",
    "YUptYU12YVB/YVOIYVaRYVmaYVyjYV+sYWK1YWW+YWjHYWvQYW7ZYXEKbC4TbDEcbDQlbDcubDo3bD1AbEBJbENSbEZbbElkbExt",
    "bE92bFJ/bFWIbFiRbFuabF6jbGGsbGS1bGe+bGrHbG3QbHDZbHMKdzATdzMcdzYldzkudzw3dz9Ad0JJd0VSd0hbd0tkd05td1F2",
    "d1R/d1eId1qRd12ad2Cjd2Osd2a1d2m+d2zHd2/Qd3LZd3UKgjITgjUcgjglgjsugj43gkFAgkRJgkdSgkpbgk1kglBtglN2glZ/",
    "glmIglyRgl+agmKjgmWsgmi1gmu+gm7HgnHQgnTZgncKjTQTjTccjToljT0ujUA3jUNAjUZJjUlSjUxbjU9kjVJtjVV2jVh/jVuI",
    "jV6RjWGajWSjjWesjWq1jW2+jXDHjXPQjXbZjXkKmDYTmDkcmDwlmD8umEI3mEVAmEhJmEtSmE5bmFFkmFRtmFd2mFp/mF2ImGCR",
    "mGOamGajmGmsmGy1mG++mHLHmHXQmHjZmHsKozgTozscoz4lo0Euo0Q3o0dAo0pJo01So1Bbo1Nko1Zto1l2o1x/o1+Io2KRo2Wa",
    "o2ijo2uso261o3G+o3THo3fQo3rZo30KrjoTrj0crkAlrkMurkY3rklArkxJrk9SrlJbrlVkrlhtrlt2rl5/rmGIrmSRrmearmqj",
    "rm2srnC1rnO+rnbHrnnQrnzZrn8KuTwTuT8cuUIluUUuuUg3uUtAuU5JuVFSuVRbuVdkuVptuV12uWB/uWOIuWaRuWmauWyjuW+s",
    "uXK1uXW+uXjHuXvQuX7ZuYEKxD4TxEEcxEQlxEcuxEo3xE1AxFBJxFNSxFZbxFlkxFxtxF92xGJ/xGWIxGiRxGuaxG6jxHGsxHS1",
    "xHe+xHrHxH3QxIDZxIMKz0ATz0Mcz0Ylz0kuz0w3z09Az1JJz1VSz1hbz1tkz15tz2F2z2R/z2eIz2qRz22az3Cjz3Osz3a1z3m+",
    "z3zHz3/Qz4LZz4U=",
);

const FIXTURE_MULTIPAGE_TIFF_B64: &str = concat!(
    "SUkqAAgAAAAKAAABBAABAAAAFAAAAAEBBAABAAAADAAAAAIBAwADAAAAhgAAAAMBAwABAAAAAQAAAAYBAwABAAAAAgAAABEBBAAB",
    "AAAAjAAAABUBAwABAAAAAwAAABYBBAABAAAADAAAABcBBAABAAAA0AIAABwBAwABAAAAAQAAAGgDAAAIAAgACAAKeMgKeMgKeMgK",
    "eMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgK",
    "eMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgK",
    "eMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgK",
    "eMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgK",
    "eMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgK",
    "eMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgK",
    "eMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgK",
    "eMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgK",
    "eMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgK",
    "eMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgKeMgAAAAASUkqAAgAAAAKAAABBAABAAAAKAAAAAEBBAABAAAAHgAAAAIB",
    "AwADAAAA5gMAAAMBAwABAAAAAQAAAAYBAwABAAAAAgAAABEBBAABAAAA7AMAABUBAwABAAAAAwAAABYBBAABAAAAHgAAABcBBAAB",
    "AAAAEA4AABwBAwABAAAAAQAAAAAAAAAIAAgACADIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArIUArI",
    "UArIUArIUArIUArIUArIUArIUArIUArIUArIUAoAAAAA",
);

fn decode_b64(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3 + 3);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b'\r' | b'\n' | b' ' | b'\t' => continue,
            other => panic!("invalid base64 byte: {other}"),
        } as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1u32 << bits) - 1;
        }
    }
    out
}

fn write_fixture(path: &Path, b64: &str) {
    fs::write(path, decode_b64(b64)).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
}

/// Small embedded inputs written into each test home's temp directory.
struct Fixtures {
    dir: PathBuf,
}

impl Fixtures {
    fn new(base: &Path) -> Self {
        let dir = base.join("fixtures");
        fs::create_dir_all(&dir).expect("create fixtures dir");
        write_fixture(&dir.join("alpha.png"), FIXTURE_ALPHA_PNG_B64);
        write_fixture(&dir.join("alpha_lossy.webp"), FIXTURE_ALPHA_WEBP_LOSSY_B64);
        write_fixture(
            &dir.join("alpha_lossless.webp"),
            FIXTURE_ALPHA_WEBP_LOSSLESS_B64,
        );
        write_fixture(&dir.join("small.png"), FIXTURE_SMALL_PNG_B64);
        write_fixture(&dir.join("probe.tiff"), FIXTURE_TIFF_B64);
        write_fixture(&dir.join("multi.tiff"), FIXTURE_MULTIPAGE_TIFF_B64);
        Self { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

// ---------------------------------------------------------------------------
// Minimal self-contained PNG decoder for verifying RGBA output pixels
// ---------------------------------------------------------------------------
// The whitelist ffmpeg has no rawvideo encoder/muxer and the crate has no
// zlib/image dependency, so these tests decode ffmpeg's 8-bit non-interlaced
// RGB/RGBA PNG outputs themselves: zlib wrapper -> DEFLATE (stored, fixed and
// dynamic Huffman) -> PNG scanline filters. This keeps the alpha assertions
// numeric (channel count, sample pixel values, alpha extrema).

struct DecodedPng {
    width: usize,
    height: usize,
    channels: usize,
    pixels: Vec<u8>,
}

impl DecodedPng {
    fn rgba(&self, x: usize, y: usize) -> [u8; 4] {
        let offset = (y * self.width + x) * self.channels;
        let p = &self.pixels[offset..offset + self.channels];
        match self.channels {
            4 => [p[0], p[1], p[2], p[3]],
            3 => [p[0], p[1], p[2], 255],
            other => panic!("unsupported decoded PNG channel count {other}"),
        }
    }

    fn alpha_at(&self, x: usize, y: usize) -> u8 {
        assert_eq!(self.channels, 4, "alpha sample requires an RGBA PNG");
        self.pixels[(y * self.width + x) * 4 + 3]
    }

    fn alpha_min_max(&self) -> (u8, u8) {
        assert_eq!(self.channels, 4, "alpha extrema require an RGBA PNG");
        let mut min = 255u8;
        let mut max = 0u8;
        for pixel in self.pixels.chunks_exact(4) {
            min = min.min(pixel[3]);
            max = max.max(pixel[3]);
        }
        (min, max)
    }
}

fn decode_png(bytes: &[u8]) -> Result<DecodedPng, String> {
    if !bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Err("not a PNG (bad signature)".into());
    }
    let mut pos = 8usize;
    let mut width = 0usize;
    let mut height = 0usize;
    let mut bit_depth = 0u8;
    let mut color_type = 0u8;
    let mut interlace = 0u8;
    let mut idat: Vec<u8> = Vec::new();
    let mut saw_end = false;
    while pos + 8 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let kind = &bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start
            .checked_add(len)
            .ok_or("PNG chunk length overflow")?;
        if data_end + 4 > bytes.len() {
            return Err("truncated PNG chunk".into());
        }
        let data = &bytes[data_start..data_end];
        match kind {
            b"IHDR" => {
                if len < 13 {
                    return Err("short IHDR".into());
                }
                width = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
                height = u32::from_be_bytes([data[4], data[5], data[6], data[7]]) as usize;
                bit_depth = data[8];
                color_type = data[9];
                interlace = data[12];
            }
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => {
                saw_end = true;
                break;
            }
            _ => {}
        }
        pos = data_end + 4; // skip CRC
    }
    if !saw_end {
        return Err("PNG missing IEND".into());
    }
    if bit_depth != 8 || interlace != 0 {
        return Err(format!(
            "unsupported PNG depth {bit_depth} interlace {interlace}"
        ));
    }
    let channels = match color_type {
        2 => 3usize,
        6 => 4usize,
        other => return Err(format!("unsupported PNG color type {other}")),
    };
    if idat.len() < 6 {
        return Err("missing zlib/IDAT data".into());
    }
    let raw = inflate_zlib(&idat)?;
    let stride = width.checked_mul(channels).ok_or("width overflow")?;
    let expected = height.checked_mul(stride + 1).ok_or("height overflow")?;
    if raw.len() < expected {
        return Err(format!(
            "inflated {} bytes, expected at least {expected}",
            raw.len()
        ));
    }
    let mut pixels = vec![0u8; width * height * channels];
    let mut prev = vec![0u8; stride];
    for y in 0..height {
        let row_in = &raw[y * (stride + 1)..(y + 1) * (stride + 1)];
        let filter = row_in[0];
        let src = &row_in[1..];
        let mut row = vec![0u8; stride];
        for x in 0..stride {
            let left = if x >= channels { row[x - channels] } else { 0 };
            let up = prev[x];
            let up_left = if x >= channels { prev[x - channels] } else { 0 };
            let predictor = match filter {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((left as u16 + up as u16) / 2) as u8,
                4 => paeth(left, up, up_left),
                other => return Err(format!("unsupported PNG filter {other}")),
            };
            row[x] = src[x].wrapping_add(predictor);
        }
        pixels[y * stride..(y + 1) * stride].copy_from_slice(&row);
        prev = row;
    }
    Ok(DecodedPng {
        width,
        height,
        channels,
        pixels,
    })
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i32 + b as i32 - c as i32;
    let pa = (p - a as i32).abs();
    let pb = (p - b as i32).abs();
    let pc = (p - c as i32).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

struct BitCursor<'a> {
    data: &'a [u8],
    byte: usize,
    bit: u8,
}

impl<'a> BitCursor<'a> {
    fn read_bit(&mut self) -> Result<u32, String> {
        let byte = *self
            .data
            .get(self.byte)
            .ok_or("DEFLATE: unexpected end of stream")?;
        let value = ((byte >> self.bit) & 1) as u32;
        self.bit += 1;
        if self.bit == 8 {
            self.bit = 0;
            self.byte += 1;
        }
        Ok(value)
    }

    fn read_bits(&mut self, count: u32) -> Result<u32, String> {
        let mut value = 0u32;
        for i in 0..count {
            value |= self.read_bit()? << i;
        }
        Ok(value)
    }

    fn align(&mut self) {
        if self.bit != 0 {
            self.bit = 0;
            self.byte += 1;
        }
    }

    fn read_aligned_u16(&mut self) -> Result<u32, String> {
        if self.bit != 0 {
            return Err("DEFLATE: not byte-aligned".into());
        }
        let lo = *self
            .data
            .get(self.byte)
            .ok_or("DEFLATE: truncated stored header")? as u32;
        let hi = *self
            .data
            .get(self.byte + 1)
            .ok_or("DEFLATE: truncated stored header")? as u32;
        self.byte += 2;
        Ok(lo | (hi << 8))
    }

    fn read_aligned_bytes(&mut self, count: usize, out: &mut Vec<u8>) -> Result<(), String> {
        if self.bit != 0 {
            return Err("DEFLATE: not byte-aligned".into());
        }
        let end = self
            .byte
            .checked_add(count)
            .ok_or("DEFLATE: stored length overflow")?;
        let slice = self
            .data
            .get(self.byte..end)
            .ok_or("DEFLATE: truncated stored block")?;
        out.extend_from_slice(slice);
        self.byte = end;
        Ok(())
    }
}

struct Huffman {
    entries: Vec<(u8, u16, u16)>,
    max_bits: u8,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Self, String> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len > 15 {
                return Err(format!("DEFLATE: Huffman code length {len} > 15"));
            }
            if len > 0 {
                counts[len as usize] += 1;
            }
        }
        let mut next_code = [0u16; 16];
        let mut code = 0u16;
        let mut max_bits = 0u8;
        for bits in 1..=15usize {
            code = (code + counts[bits - 1]) << 1;
            next_code[bits] = code;
            if counts[bits] != 0 {
                max_bits = bits as u8;
            }
        }
        let mut entries = Vec::new();
        for (symbol, &len) in lengths.iter().enumerate() {
            if len == 0 {
                continue;
            }
            let index = len as usize;
            let symbol_code = next_code[index];
            next_code[index] = next_code[index].wrapping_add(1);
            entries.push((len, symbol_code, symbol as u16));
        }
        Ok(Self { entries, max_bits })
    }

    fn decode(&self, bits: &mut BitCursor) -> Result<u16, String> {
        let mut code = 0u16;
        for len in 1..=self.max_bits {
            code = (code << 1) | bits.read_bit()? as u16;
            if let Some(&(_, _, symbol)) = self
                .entries
                .iter()
                .find(|&&(l, c, _)| l == len && c == code)
            {
                return Ok(symbol);
            }
        }
        Err("DEFLATE: invalid Huffman code".into())
    }
}

fn decode_huffman_block(
    bits: &mut BitCursor,
    lit: &Huffman,
    dist: &Huffman,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    const LENGTH_BASE: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LENGTH_EXTRA: [u32; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u32; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    loop {
        let symbol = lit.decode(bits)?;
        if symbol < 256 {
            out.push(symbol as u8);
        } else if symbol == 256 {
            return Ok(());
        } else if symbol <= 285 {
            let index = (symbol - 257) as usize;
            let length =
                LENGTH_BASE[index] as usize + bits.read_bits(LENGTH_EXTRA[index])? as usize;
            let dist_symbol = dist.decode(bits)? as usize;
            if dist_symbol >= 30 {
                return Err(format!("DEFLATE: invalid distance symbol {dist_symbol}"));
            }
            let distance =
                DIST_BASE[dist_symbol] as usize + bits.read_bits(DIST_EXTRA[dist_symbol])? as usize;
            if distance == 0 || distance > out.len() {
                return Err(format!(
                    "DEFLATE: distance {distance} beyond output {}",
                    out.len()
                ));
            }
            for _ in 0..length {
                let byte = out[out.len() - distance];
                out.push(byte);
            }
        } else {
            return Err(format!("DEFLATE: invalid literal/length symbol {symbol}"));
        }
        if out.len() > 64 * 1024 * 1024 {
            return Err("DEFLATE: output too large".into());
        }
    }
}

fn inflate_zlib(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 6 {
        return Err("zlib stream too short".into());
    }
    let cmf = data[0];
    let flg = data[1];
    if cmf & 0x0F != 8 {
        return Err("zlib: unsupported compression method".into());
    }
    if ((cmf as u16) * 256 + flg as u16) % 31 != 0 {
        return Err("zlib: bad header check".into());
    }
    if flg & 0x20 != 0 {
        return Err("zlib: preset dictionary not supported".into());
    }
    let mut bits = BitCursor {
        data,
        byte: 2,
        bit: 0,
    };
    let mut out: Vec<u8> = Vec::new();
    loop {
        let last = bits.read_bits(1)?;
        let block_type = bits.read_bits(2)?;
        match block_type {
            0 => {
                bits.align();
                let len = bits.read_aligned_u16()? as usize;
                let nlen = bits.read_aligned_u16()?;
                if len as u32 != (!nlen & 0xFFFF) {
                    return Err("DEFLATE: stored length mismatch".into());
                }
                bits.read_aligned_bytes(len, &mut out)?;
            }
            1 => {
                let mut lit_lengths = [0u8; 288];
                for (i, len) in lit_lengths.iter_mut().enumerate() {
                    *len = match i {
                        0..=143 => 8,
                        144..=255 => 9,
                        256..=279 => 7,
                        _ => 8,
                    };
                }
                let lit = Huffman::new(&lit_lengths)?;
                let dist = Huffman::new(&[5u8; 32])?;
                decode_huffman_block(&mut bits, &lit, &dist, &mut out)?;
            }
            2 => {
                let hlit = bits.read_bits(5)? as usize + 257;
                let hdist = bits.read_bits(5)? as usize + 1;
                let hclen = bits.read_bits(4)? as usize + 4;
                const ORDER: [usize; 19] = [
                    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
                ];
                let mut code_lengths = [0u8; 19];
                for i in 0..hclen {
                    code_lengths[ORDER[i]] = bits.read_bits(3)? as u8;
                }
                let code_table = Huffman::new(&code_lengths)?;
                let mut lengths: Vec<u8> = Vec::with_capacity(hlit + hdist);
                while lengths.len() < hlit + hdist {
                    let symbol = code_table.decode(&mut bits)?;
                    match symbol {
                        0..=15 => lengths.push(symbol as u8),
                        16 => {
                            let prev = *lengths
                                .last()
                                .ok_or("DEFLATE: repeat with no previous length")?;
                            let repeat = bits.read_bits(2)? as usize + 3;
                            for _ in 0..repeat {
                                lengths.push(prev);
                            }
                        }
                        17 => {
                            let repeat = bits.read_bits(3)? as usize + 3;
                            for _ in 0..repeat {
                                lengths.push(0);
                            }
                        }
                        18 => {
                            let repeat = bits.read_bits(7)? as usize + 11;
                            for _ in 0..repeat {
                                lengths.push(0);
                            }
                        }
                        _ => return Err("DEFLATE: bad code-length symbol".into()),
                    }
                    if lengths.len() > hlit + hdist {
                        return Err("DEFLATE: code-length overflow".into());
                    }
                }
                let lit = Huffman::new(&lengths[..hlit])?;
                let dist = Huffman::new(&lengths[hlit..hlit + hdist])?;
                decode_huffman_block(&mut bits, &lit, &dist, &mut out)?;
            }
            _ => return Err("DEFLATE: reserved block type".into()),
        }
        if last == 1 {
            break;
        }
    }
    let tail_start = data.len() - 4;
    let expected = u32::from_be_bytes([
        data[tail_start],
        data[tail_start + 1],
        data[tail_start + 2],
        data[tail_start + 3],
    ]);
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &byte in &out {
        s1 = (s1 + byte as u32) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    let actual = (s2 << 16) | s1;
    if actual != expected {
        return Err(format!(
            "zlib Adler-32 mismatch: {actual:08x} != {expected:08x}"
        ));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Parameter helpers (validated through params.rs against the real models)
// ---------------------------------------------------------------------------

fn validate(
    home: &Home,
    kind: OutputKind,
    model: &str,
    second: Option<&str>,
    mix_ratio: f64,
    format: &str,
    scale: Option<f64>,
    width: Option<u32>,
    height: Option<u32>,
    crop: bool,
) -> ParsedParams {
    let raw = UpscaleParams {
        model: model.to_owned(),
        second_model: second.map(str::to_owned),
        mix_ratio,
        output_format: format.to_owned(),
        scale,
        width,
        height,
        crop,
    };
    validate_params(&home.models_dir(), &raw, kind)
        .unwrap_or_else(|e| panic!("validate_params rejected the test parameters: {e}"))
}

fn image_scale(
    home: &Home,
    model: &str,
    second: Option<&str>,
    ratio: f64,
    fmt: &str,
    scale: f64,
) -> ParsedParams {
    validate(
        home,
        OutputKind::Image,
        model,
        second,
        ratio,
        fmt,
        Some(scale),
        None,
        None,
        false,
    )
}

fn image_dim(
    home: &Home,
    model: &str,
    second: Option<&str>,
    ratio: f64,
    fmt: &str,
    width: u32,
    height: u32,
    crop: bool,
) -> ParsedParams {
    validate(
        home,
        OutputKind::Image,
        model,
        second,
        ratio,
        fmt,
        None,
        Some(width),
        Some(height),
        crop,
    )
}

fn video_scale(
    home: &Home,
    model: &str,
    second: Option<&str>,
    ratio: f64,
    fmt: &str,
    scale: f64,
) -> ParsedParams {
    validate(
        home,
        OutputKind::Video,
        model,
        second,
        ratio,
        fmt,
        Some(scale),
        None,
        None,
        false,
    )
}

// ---------------------------------------------------------------------------
// Progress recorder + assertions
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
struct Event {
    stage: Stage,
    progress: u32,
    done: Option<u32>,
    total: Option<u32>,
}

#[derive(Clone, Default)]
struct Recorder {
    events: Arc<Mutex<Vec<Event>>>,
}

impl Recorder {
    fn new() -> Self {
        Self::default()
    }

    fn callback(&self) -> impl Fn(Stage, u32, Option<u32>, Option<u32>) + Send + Sync + '_ {
        let events = Arc::clone(&self.events);
        move |stage, progress, done, total| {
            events.lock().unwrap().push(Event {
                stage,
                progress,
                done,
                total,
            });
        }
    }

    fn events(&self) -> Vec<Event> {
        self.events.lock().unwrap().clone()
    }
}

fn assert_monotonic(events: &[Event]) {
    let mut last = 0u32;
    for (i, event) in events.iter().enumerate() {
        assert!(
            event.progress <= 100,
            "progress above 100 at event {i}: {event:?}"
        );
        assert!(
            event.progress >= last,
            "progress went backwards at event {i}: {event:?} (previous {last})"
        );
        last = event.progress;
    }
}

fn assert_done(events: &[Event]) {
    let last = events
        .last()
        .unwrap_or_else(|| panic!("no progress events were reported"));
    assert_eq!(
        last.stage,
        Stage::Done,
        "last stage must be Done, got: {events:?}"
    );
    assert_eq!(
        last.progress, 100,
        "Done must be reported with progress 100"
    );
    assert_monotonic(events);
}

fn assert_has_stage(events: &[Event], stage: Stage) {
    assert!(
        events.iter().any(|e| e.stage == stage),
        "expected stage {stage:?} in progress events: {events:?}"
    );
}

fn assert_no_stage(events: &[Event], stage: Stage) {
    assert!(
        events.iter().all(|e| e.stage != stage),
        "stage {stage:?} must not appear in progress events: {events:?}"
    );
}

/// No single-image intermediates (pipe4x_/dim_/stg1_/stg2_) left in TMP root.
fn assert_no_image_intermediates(home: &Home) {
    let tmp = home.tmp_dir();
    if let Ok(entries) = fs::read_dir(&tmp) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let leftover = name.starts_with("pipe4x_")
                || name.starts_with("dim_")
                || name.starts_with("stg1_")
                || name.starts_with("stg2_");
            assert!(!leftover, "leftover image intermediate in TMP: {name}");
        }
    }
}

fn assert_no_frame_intermediates(home: &Home, task_id: &str) {
    let tmp = home.tmp_dir();
    for dir in ["frames", "out_frames", "frames_4x"] {
        let path = tmp.join(dir).join(task_id);
        assert!(
            !path.exists(),
            "video intermediate must not remain after the task: {}",
            path.display()
        );
    }
}

// ---------------------------------------------------------------------------
// Real ffmpeg helpers for building clips and verifying outputs
// ---------------------------------------------------------------------------

/// ffmpeg -hide_banner -i <video> stderr text (ffmpeg exits 1 with no output,
/// which is fine: we only want the probe text).
fn ffmpeg_probe(home: &Home, video: &Path) -> String {
    let args = vec![
        "-hide_banner".to_owned(),
        "-i".to_owned(),
        video.to_string_lossy().into_owned(),
    ];
    let out = process::run(
        &home.ffmpeg_path(),
        &args,
        Some(&home.root),
        Some(Duration::from_secs(30)),
    )
    .expect("spawn ffmpeg probe");
    out.stderr
}

/// Create a small test clip from the real sample video with the real ffmpeg.
fn make_clip(home: &Home, source: &Path, output: &Path, extra: &[&str]) {
    let mut args: Vec<String> = vec![
        "-hide_banner".to_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
        "-y".to_owned(),
        "-i".to_owned(),
        source.to_string_lossy().into_owned(),
    ];
    args.extend(extra.iter().map(|s| (*s).to_owned()));
    args.push(output.to_string_lossy().into_owned());
    let out = process::run(
        &home.ffmpeg_path(),
        &args,
        Some(&home.root),
        Some(Duration::from_secs(120)),
    )
    .expect("spawn ffmpeg clip creation");
    assert!(
        out.success(),
        "ffmpeg clip creation failed (code {:?}): {}",
        out.code,
        out.stderr_tail(800)
    );
    assert!(
        output.is_file(),
        "clip was not created: {}",
        output.display()
    );
}

/// Decode the first video frame to a PNG with ffmpeg and return its dimensions.
fn extract_first_frame(home: &Home, video: &Path, png: &Path) -> (u32, u32) {
    let args = vec![
        "-hide_banner".to_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
        "-y".to_owned(),
        "-i".to_owned(),
        video.to_string_lossy().into_owned(),
        "-frames:v".to_owned(),
        "1".to_owned(),
        png.to_string_lossy().into_owned(),
    ];
    let out = process::run(
        &home.ffmpeg_path(),
        &args,
        Some(&home.root),
        Some(Duration::from_secs(60)),
    )
    .expect("spawn ffmpeg frame extraction");
    assert!(
        out.success(),
        "ffmpeg frame extraction failed (code {:?}): {}",
        out.code,
        out.stderr_tail(800)
    );
    ffmpeg::image_dimensions(png).expect("frame PNG dimensions")
}

/// Structural GIF walk (header, logical screen, color tables, extension and
/// image sub-blocks) returning the number of image descriptors. The bundled
/// ffmpeg build has no GIF demuxer/decoder, so a GIF result is verified by
/// walking its blocks and requiring the 0x3B trailer instead of probing it.
fn gif_frame_count(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < 14 || !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return None;
    }
    let packed = bytes[10];
    let mut i = 13usize;
    if packed & 0x80 != 0 {
        i += 3usize * (1usize << ((packed & 0x07) + 1));
    }
    let mut frames = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            0x3B => return Some(frames),
            0x21 => {
                // Extension: introducer + label, then length-prefixed sub-blocks.
                i += 2;
                loop {
                    let len = *bytes.get(i)? as usize;
                    i += 1;
                    if len == 0 {
                        break;
                    }
                    i += len;
                    if i > bytes.len() {
                        return None;
                    }
                }
            }
            0x2C => {
                // Image descriptor: left/top/width/height (8 bytes) + packed.
                frames += 1;
                i += 1;
                if i + 9 > bytes.len() {
                    return None;
                }
                let local_packed = bytes[i + 8];
                i += 9;
                if local_packed & 0x80 != 0 {
                    i += 3usize * (1usize << ((local_packed & 0x07) + 1));
                }
                // LZW minimum code size, then the image data sub-blocks.
                let _lzw_min = *bytes.get(i)?;
                i += 1;
                loop {
                    let len = *bytes.get(i)? as usize;
                    i += 1;
                    if len == 0 {
                        break;
                    }
                    i += len;
                    if i > bytes.len() {
                        return None;
                    }
                }
            }
            _ => return None,
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Image pipeline tests
// ---------------------------------------------------------------------------

#[test]
fn single_2x_default_anime_model() {
    let _serial = serial();
    let th = TestHome::new();
    // Empty model -> default anime model; 220x220 source -> 440x440 at 2x.
    let parsed = image_scale(&th.home, "", None, 0.5, "png", 2.0);
    assert_eq!(parsed.model, "realesrgan-x4plus-anime");

    let rec = Recorder::new();
    let report = rec.callback();
    let tid = "11112222";
    let results = pipeline::run_single(
        &th.home,
        tid,
        &th.input1.to_string_lossy(),
        &parsed,
        &report,
    )
    .expect("single image upscale");
    assert_eq!(results.len(), 1);
    let path = PathBuf::from(&results[0].path);
    assert!(
        path.is_absolute(),
        "result path must be absolute: {}",
        path.display()
    );
    assert_eq!(
        path.parent(),
        Some(th.home.tmp_dir().join("single").as_path()),
        "single output must live in TMP/single"
    );
    assert_eq!(
        results[0].filename,
        path.file_name().unwrap().to_string_lossy()
    );
    let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
    let hex = stem
        .strip_prefix("out_")
        .expect("single output name must start with out_");
    assert_eq!(hex.len(), 32, "out_<32 hex>: {stem}");
    assert!(
        hex.chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
        "random hex must be lowercase: {hex}"
    );
    assert_eq!(path.extension().unwrap().to_string_lossy(), "png");
    assert!(path.is_file());
    assert_eq!(
        ffmpeg::image_dimensions(&path).expect("output dimensions"),
        (440, 440)
    );

    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::Preparing);
    assert_has_stage(&events, Stage::Upscaling);
    assert_has_stage(&events, Stage::Resizing);
    assert_no_image_intermediates(&th.home);
    assert!(!th.home.tmp_dir().join("results").join(tid).exists());
}

#[test]
fn single_dimension_contain_fits_inside_target() {
    let _serial = serial();
    let th = TestHome::new();
    // 220x220 into 600x400 contain -> 400x400.
    let parsed = image_dim(&th.home, "", None, 0.5, "png", 600, 400, false);
    let rec = Recorder::new();
    let report = rec.callback();
    let results = pipeline::run_single(
        &th.home,
        "d1f00001",
        &th.input1.to_string_lossy(),
        &parsed,
        &report,
    )
    .expect("dimension contain");
    assert_eq!(results.len(), 1);
    let path = PathBuf::from(&results[0].path);
    assert_eq!(ffmpeg::image_dimensions(&path).unwrap(), (400, 400));

    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::Upscaling);
    assert_no_stage(&events, Stage::Blending);
    let first_resize = events
        .iter()
        .position(|e| e.stage == Stage::Resizing)
        .expect("Resizing stage");
    let last_upscale = events
        .iter()
        .rposition(|e| e.stage == Stage::Upscaling)
        .expect("Upscaling stage");
    assert!(
        last_upscale < first_resize,
        "filter upscale stage must precede the resize stage"
    );
    assert_no_image_intermediates(&th.home);
}

#[test]
fn single_dimension_cover_crops_to_exact_target() {
    let _serial = serial();
    let th = TestHome::new();
    // 220x220 -> cover 600x400: mid 600x600 then center-crop to 600x400.
    let parsed = image_dim(&th.home, "", None, 0.5, "png", 600, 400, true);
    let rec = Recorder::new();
    let report = rec.callback();
    let results = pipeline::run_single(
        &th.home,
        "d1f00002",
        &th.input1.to_string_lossy(),
        &parsed,
        &report,
    )
    .expect("dimension cover/crop");
    assert_eq!(results.len(), 1);
    let path = PathBuf::from(&results[0].path);
    assert_eq!(ffmpeg::image_dimensions(&path).unwrap(), (600, 400));

    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::Upscaling);
    assert_has_stage(&events, Stage::Resizing);
    assert_no_stage(&events, Stage::Blending);
    assert_no_image_intermediates(&th.home);
}

#[test]
fn blend_two_models_and_ratio_extremes() {
    let _serial = serial();
    let th = TestHome::new();

    // 0.5: two model passes (a real blend), names resolve to on-disk stems.
    let parsed = image_scale(
        &th.home,
        "realesrgan-x4plus-anime",
        Some("realesr-animevideov3"),
        0.5,
        "png",
        2.0,
    );
    assert_eq!(parsed.model, "realesrgan-x4plus-anime");
    assert_eq!(parsed.model2.as_deref(), Some("realesr-animevideov3-x4"));
    let rec = Recorder::new();
    let report = rec.callback();
    let results = pipeline::run_single(
        &th.home,
        "b1e0d001",
        &th.input1.to_string_lossy(),
        &parsed,
        &report,
    )
    .expect("two-model blend at ratio 0.5");
    assert_eq!(results.len(), 1);
    let out = PathBuf::from(&results[0].path);
    assert_eq!(ffmpeg::image_dimensions(&out).unwrap(), (440, 440));
    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::Blending);
    assert_no_image_intermediates(&th.home);

    // 1.0: both model passes run, then blend copies the second output through.
    let parsed_one = image_scale(
        &th.home,
        "realesrgan-x4plus-anime",
        Some("realesr-animevideov3"),
        1.0,
        "png",
        1.0,
    );
    let rec_one = Recorder::new();
    let report_one = rec_one.callback();
    let results_one = pipeline::run_single(
        &th.home,
        "b1e0d002",
        &th.input1.to_string_lossy(),
        &parsed_one,
        &report_one,
    )
    .expect("blend at ratio 1.0");
    let out_one = PathBuf::from(&results_one[0].path);
    assert_eq!(ffmpeg::image_dimensions(&out_one).unwrap(), (220, 220));
    let events_one = rec_one.events();
    assert_done(&events_one);
    assert_has_stage(&events_one, Stage::Blending);
    assert_no_image_intermediates(&th.home);

    // 0.0: the legacy condition (mix_ratio > 0) skips the blend path entirely.
    let parsed_zero = image_scale(
        &th.home,
        "realesrgan-x4plus-anime",
        Some("realesr-animevideov3"),
        0.0,
        "png",
        2.0,
    );
    let rec_zero = Recorder::new();
    let report_zero = rec_zero.callback();
    let results_zero = pipeline::run_single(
        &th.home,
        "b1e0d003",
        &th.input1.to_string_lossy(),
        &parsed_zero,
        &report_zero,
    )
    .expect("ratio 0.0 skips blending");
    assert_eq!(
        ffmpeg::image_dimensions(Path::new(&results_zero[0].path)).unwrap(),
        (440, 440)
    );
    let events_zero = rec_zero.events();
    assert_done(&events_zero);
    assert_no_stage(&events_zero, Stage::Blending);
    assert_no_image_intermediates(&th.home);
}

#[test]
fn ffmpeg_image_ops_resize_crop_blend_and_ratio_extremes() {
    let _serial = serial();
    let th = TestHome::new();
    let tmp = th.dir.path().join("ops");
    fs::create_dir_all(&tmp).expect("ops dir");

    let resized = tmp.join("resized.png");
    ffmpeg::resize(&th.home, &th.input1, &resized, 123, 77).expect("resize");
    assert_eq!(ffmpeg::image_dimensions(&resized).unwrap(), (123, 77));

    let half = tmp.join("half.png");
    ffmpeg::resize_by_scale(&th.home, &th.input1, &half, 0.5).expect("resize_by_scale 0.5");
    assert_eq!(ffmpeg::image_dimensions(&half).unwrap(), (110, 110));

    let cropped = tmp.join("cropped.png");
    ffmpeg::crop(&th.home, &th.input1, &cropped, 100, 50).expect("crop");
    assert_eq!(ffmpeg::image_dimensions(&cropped).unwrap(), (100, 50));

    let same = tmp.join("blend_same.png");
    ffmpeg::blend(&th.home, &th.input1, &th.input1, &same, 0.5).expect("blend same dimensions");
    assert_eq!(ffmpeg::image_dimensions(&same).unwrap(), (220, 220));
    assert!(
        fs::metadata(&same).unwrap().len() > 1000,
        "blended output is suspiciously small"
    );

    // input1 is 220x220 and input2 is 256x256: the scale+pad branch.
    let mixed = tmp.join("blend_mixed.png");
    ffmpeg::blend(&th.home, &th.input1, &th.input2, &mixed, 0.5)
        .expect("blend different dimensions");
    assert_eq!(ffmpeg::image_dimensions(&mixed).unwrap(), (220, 220));
    assert!(fs::metadata(&mixed).unwrap().len() > 1000);

    // Ratio extremes with a matching output extension are byte-for-byte
    // copies of the chosen input, without ffmpeg.
    let zero = tmp.join("blend_zero.jpg");
    ffmpeg::blend(&th.home, &th.input1, &th.input2, &zero, 0.0).expect("blend ratio 0");
    assert_eq!(
        fs::read(&zero).unwrap(),
        fs::read(&th.input1).unwrap(),
        "ratio 0 must copy A verbatim"
    );
    let one = tmp.join("blend_one.jpg");
    ffmpeg::blend(&th.home, &th.input1, &th.input2, &one, 1.0).expect("blend ratio 1");
    assert_eq!(
        fs::read(&one).unwrap(),
        fs::read(&th.input2).unwrap(),
        "ratio 1 must copy B verbatim"
    );
    let negative = tmp.join("blend_negative.jpg");
    ffmpeg::blend(&th.home, &th.input1, &th.input2, &negative, -0.25)
        .expect("blend negative ratio");
    assert_eq!(
        fs::read(&negative).unwrap(),
        fs::read(&th.input1).unwrap(),
        "ratio < 0 must copy A verbatim"
    );
    let over = tmp.join("blend_over.jpg");
    ffmpeg::blend(&th.home, &th.input1, &th.input2, &over, 1.25).expect("blend ratio > 1");
    assert_eq!(
        fs::read(&over).unwrap(),
        fs::read(&th.input2).unwrap(),
        "ratio > 1 must copy B verbatim"
    );
    // A different output extension is re-encoded instead of copying PNG bytes
    // under a .jpg name (see dual_model_ratio_one_jpg... for the pipeline case).
    let converted = tmp.join("blend_converted.jpg");
    ffmpeg::blend(
        &th.home,
        &tmp.join("blend_same.png"),
        &tmp.join("blend_same.png"),
        &converted,
        1.0,
    )
    .expect("blend same-size PNG -> jpg re-encode");
    let converted_bytes = fs::read(&converted).unwrap();
    assert_eq!(
        &converted_bytes[..3],
        &[0xFF, 0xD8, 0xFF],
        "converted output must be JPEG"
    );
    assert_eq!(ffmpeg::image_dimensions(&converted).unwrap(), (220, 220));

    let missing = tmp.join("missing.png");
    let err =
        ffmpeg::blend(&th.home, &tmp.join("nope.jpg"), &th.input1, &missing, 0.5).unwrap_err();
    assert!(err.contains("Input A not found"), "unexpected error: {err}");
    assert!(!missing.exists());
}

// ---------------------------------------------------------------------------
// Batch / directory tests
// ---------------------------------------------------------------------------

#[test]
fn batch_files_use_legacy_names_in_task_results_dir() {
    let _serial = serial();
    let th = TestHome::new();
    let parsed = image_scale(&th.home, "", None, 0.5, "png", 2.0);
    let rec = Recorder::new();
    let report = rec.callback();
    let tid = "ba7c4001";
    let files = vec![
        th.input1.to_string_lossy().into_owned(),
        "/nonexistent/missing.jpg".to_owned(),
        th.input2.to_string_lossy().into_owned(),
    ];
    let results =
        pipeline::run_files(&th.home, tid, &files, &parsed, &report).expect("batch files");
    assert_eq!(
        results.len(),
        2,
        "a missing input is ignored like legacy submit_files"
    );

    let dir = th.home.tmp_dir().join("results").join(tid);
    assert_eq!(results[0].filename, "input_x2.png");
    assert_eq!(results[1].filename, "input2_x2.png");
    assert_eq!(PathBuf::from(&results[0].path), dir.join("input_x2.png"));
    assert_eq!(PathBuf::from(&results[1].path), dir.join("input2_x2.png"));
    assert_eq!(
        ffmpeg::image_dimensions(Path::new(&results[0].path)).unwrap(),
        (440, 440)
    );
    assert_eq!(
        ffmpeg::image_dimensions(Path::new(&results[1].path)).unwrap(),
        (512, 512)
    );

    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::Upscaling);
    assert_has_stage(&events, Stage::Resizing);
    assert_no_image_intermediates(&th.home);
}

#[test]
fn directory_custom_output_dir_and_sorted_names() {
    let _serial = serial();
    let th = TestHome::new();
    let dir_in = th.dir.path().join("dir_in");
    let dir_out = th.dir.path().join("dir_out");
    fs::create_dir_all(&dir_in).unwrap();
    fs::copy(&th.input1, dir_in.join("a.jpg")).unwrap();
    fs::copy(&th.input2, dir_in.join("b.jpg")).unwrap();
    fs::write(dir_in.join("notes.txt"), b"not an image").unwrap();
    // Directories are ignored even when their name looks like an image.
    fs::create_dir_all(dir_in.join("nested.jpg")).unwrap();

    let parsed = image_scale(&th.home, "", None, 0.5, "png", 2.0);
    let rec = Recorder::new();
    let report = rec.callback();
    let tid = "d1ec7001";
    let results = pipeline::run_directory(
        &th.home,
        tid,
        &dir_in.to_string_lossy(),
        Some(&dir_out.to_string_lossy()),
        &parsed,
        &report,
    )
    .expect("directory custom output dir");
    assert_eq!(
        results.len(),
        2,
        "only the two real image files are processed"
    );
    assert_eq!(results[0].filename, "a_x2.png");
    assert_eq!(results[1].filename, "b_x2.png");
    for result in &results {
        let path = PathBuf::from(&result.path);
        assert!(path.is_absolute());
        assert_eq!(
            path.parent(),
            Some(dir_out.as_path()),
            "custom output dir must be used"
        );
        assert!(path.is_file());
        assert_eq!(result.filename, path.file_name().unwrap().to_string_lossy());
    }
    assert_eq!(
        ffmpeg::image_dimensions(Path::new(&results[0].path)).unwrap(),
        (440, 440)
    );
    assert_eq!(
        ffmpeg::image_dimensions(Path::new(&results[1].path)).unwrap(),
        (512, 512)
    );

    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::Upscaling);
    assert_no_image_intermediates(&th.home);
    assert!(
        !th.home.tmp_dir().join("results").join(tid).exists(),
        "a custom output dir must not create a TMP results dir"
    );
}

#[test]
fn directory_defaults_to_tmp_results_task_dir_and_handles_empty_dirs() {
    let _serial = serial();
    let th = TestHome::new();
    let dir_in = th.dir.path().join("dir_default_in");
    fs::create_dir_all(&dir_in).unwrap();
    fs::copy(&th.input1, dir_in.join("c.jpg")).unwrap();
    let parsed = image_scale(&th.home, "", None, 0.5, "png", 2.0);

    let rec = Recorder::new();
    let report = rec.callback();
    let tid = "d1ec7002";
    let results = pipeline::run_directory(
        &th.home,
        tid,
        &dir_in.to_string_lossy(),
        None,
        &parsed,
        &report,
    )
    .expect("directory default output");
    assert_eq!(results.len(), 1);
    let expected = th.home.tmp_dir().join("results").join(tid).join("c_x2.png");
    assert_eq!(PathBuf::from(&results[0].path), expected);
    assert_eq!(results[0].filename, "c_x2.png");
    assert_eq!(ffmpeg::image_dimensions(&expected).unwrap(), (440, 440));
    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::Upscaling);

    // Empty directory: legacy behaviour is success with no results, progress 100.
    let empty = th.dir.path().join("empty_in");
    fs::create_dir_all(&empty).unwrap();
    let rec_empty = Recorder::new();
    let report_empty = rec_empty.callback();
    let empty_results = pipeline::run_directory(
        &th.home,
        "d1ec7003",
        &empty.to_string_lossy(),
        None,
        &parsed,
        &report_empty,
    )
    .expect("empty directory is not an error");
    assert!(empty_results.is_empty());
    let empty_events = rec_empty.events();
    assert_done(&empty_events);
    assert_no_image_intermediates(&th.home);
}

// ---------------------------------------------------------------------------
// Video tests
// ---------------------------------------------------------------------------

#[test]
fn video_probe_and_filter_detection_use_real_tools() {
    let _serial = serial();
    let th = TestHome::new();

    let info = ffmpeg::probe_video_info(&th.home, &th.source_video);
    assert_eq!(info.width, Some(640), "demo video width");
    assert_eq!(info.height, Some(480), "demo video height");
    assert_eq!(
        info.fps, 23.98,
        "demo video fps (parsed from ffmpeg stderr)"
    );
    let duration = info.duration.expect("demo video duration");
    assert!(
        (duration - 7.55).abs() < 0.06,
        "demo video duration: {duration}"
    );

    assert!(
        ffmpeg::detect_realesrgan_filter(&th.home),
        "the bundled ffmpeg must register the in-process realesrgan filter"
    );
    assert!(
        ffmpeg::detect_realesrgan_filter(&th.home),
        "second detection is served from the cache"
    );

    let probe = ffmpeg_probe(&th.home, &th.source_video);
    assert!(
        probe.contains("Audio: aac"),
        "demo video must carry AAC audio: {probe}"
    );
}

#[test]
fn video_single_pass_mp4_preserves_audio_and_uses_realesrgan_filter() {
    let _serial = serial();
    let th = TestHome::new();
    assert!(
        ffmpeg::detect_realesrgan_filter(&th.home),
        "bundled ffmpeg must register the realesrgan filter for the single-pass test"
    );

    // A short remuxed clip of the real demo video: audio stream copied, to
    // keep the real filter run reasonable.
    let clip = th.dir.path().join("short.mp4");
    make_clip(
        &th.home,
        &th.source_video,
        &clip,
        &["-t", "0.8", "-c", "copy", "-movflags", "+faststart"],
    );
    let clip_probe = ffmpeg_probe(&th.home, &clip);
    assert!(
        clip_probe.contains("Audio: aac"),
        "clip must carry audio: {clip_probe}"
    );

    let parsed = video_scale(&th.home, "", None, 0.5, "mp4", 2.0);
    assert_eq!(parsed.model, "realesrgan-x4plus-anime");
    let rec = Recorder::new();
    let report = rec.callback();
    let tid = "e1e1e1e1";
    let results = pipeline::run_video(&th.home, tid, &clip.to_string_lossy(), &parsed, &report)
        .expect("single-pass mp4 video upscale");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].filename, "output.mp4");
    let out = PathBuf::from(&results[0].path);
    assert_eq!(
        out,
        th.home
            .tmp_dir()
            .join("results")
            .join(tid)
            .join("output.mp4"),
        "video output must live at TMP/results/<task_id>/output.mp4"
    );
    assert!(out.is_file(), "output video missing: {}", out.display());

    // 640x480 @ 2x -> 1280x960 (even-sized); real picture content.
    let info = ffmpeg::probe_video_info(&th.home, &out);
    assert_eq!(
        (info.width, info.height),
        (Some(1280), Some(960)),
        "upscaled video dimensions"
    );
    let probe = ffmpeg_probe(&th.home, &out);
    assert!(
        probe.contains("Video: h264"),
        "output must be libx264: {probe}"
    );
    assert!(
        probe.contains("Audio: aac"),
        "the original audio stream must be preserved: {probe}"
    );
    assert!(
        probe.contains("1280x960"),
        "ffmpeg probe must see the upscaled dimensions: {probe}"
    );

    // First frame must be real image content, not black frames from a broken model path.
    let frame = th.dir.path().join("single_pass_frame.png");
    assert_eq!(extract_first_frame(&th.home, &out, &frame), (1280, 960));
    let frame_len = fs::metadata(&frame).unwrap().len();
    assert!(
        frame_len > 50_000,
        "first video frame looks black / empty (PNG only {frame_len} bytes)"
    );

    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::UpscalingVideo);
    assert!(
        events
            .iter()
            .any(|e| e.stage == Stage::UpscalingVideo && e.progress >= 2 && e.progress <= 99),
        "ffmpeg -progress must drive UpscalingVideo progress: {events:?}"
    );
    assert_no_frame_intermediates(&th.home, tid);
    assert_no_image_intermediates(&th.home);
}

#[test]
fn video_single_pass_gif_produces_a_real_gif() {
    let _serial = serial();
    let th = TestHome::new();
    assert!(
        ffmpeg::detect_realesrgan_filter(&th.home),
        "bundled ffmpeg must register the realesrgan filter for the single-pass GIF test"
    );

    let clip = th.dir.path().join("short_gif_src.mp4");
    make_clip(
        &th.home,
        &th.source_video,
        &clip,
        &["-t", "0.45", "-c", "copy", "-movflags", "+faststart"],
    );

    let parsed = video_scale(&th.home, "", None, 0.5, "gif", 2.0);
    let rec = Recorder::new();
    let report = rec.callback();
    let tid = "e1e1e1e2";
    let results = pipeline::run_video(&th.home, tid, &clip.to_string_lossy(), &parsed, &report)
        .expect("single-pass gif video upscale");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].filename, "output.gif");
    let out = PathBuf::from(&results[0].path);
    assert_eq!(
        out,
        th.home
            .tmp_dir()
            .join("results")
            .join(tid)
            .join("output.gif")
    );
    assert!(out.is_file());

    let bytes = fs::read(&out).unwrap();
    assert!(
        bytes.starts_with(b"GIF89a") || bytes.starts_with(b"GIF87a"),
        "output must be a real GIF file (header: {:?})",
        &bytes[..bytes.len().min(6)]
    );
    assert_eq!(
        ffmpeg::image_dimensions(&out).unwrap(),
        (1280, 960),
        "GIF dimensions @ 2x"
    );
    // The bundled whitelist ffmpeg is an encoder-only build (no GIF demuxer),
    // so verify the produced GIF structurally: complete data sub-blocks, the
    // 0x3B trailer, and several frame descriptors. A broken or empty encoding
    // would fail the trailer/sub-block walk or contain no frames.
    let frames = gif_frame_count(&bytes)
        .expect("GIF structure must be complete (sub-blocks + 0x3B trailer)");
    assert!(
        frames >= 2,
        "GIF should contain several frames, parsed {frames}"
    );
    assert!(
        bytes.len() > 100_000,
        "GIF is suspiciously small ({} bytes); the palette output looks empty",
        bytes.len()
    );

    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::UpscalingVideo);
    assert_no_frame_intermediates(&th.home, tid);
    assert_no_image_intermediates(&th.home);
}

#[test]
fn video_single_pass_dimension_cover_crop_hits_exact_target() {
    let _serial = serial();
    let th = TestHome::new();
    assert!(
        ffmpeg::detect_realesrgan_filter(&th.home),
        "bundled ffmpeg must register the realesrgan filter for the dimension video test"
    );

    let clip = th.dir.path().join("short_dim_src.mp4");
    make_clip(
        &th.home,
        &th.source_video,
        &clip,
        &["-t", "0.45", "-c", "copy", "-movflags", "+faststart"],
    );

    // 640x480 -> 320x180 crop: cover scale 0.5 gives mid 320x240 and the chain
    // center-crops to the even-adjusted exact target (320x180).
    let parsed = validate(
        &th.home,
        OutputKind::Video,
        "",
        None,
        0.5,
        "mp4",
        None,
        Some(320),
        Some(180),
        true,
    );
    let rec = Recorder::new();
    let report = rec.callback();
    let tid = "e1e1e1e3";
    let results = pipeline::run_video(&th.home, tid, &clip.to_string_lossy(), &parsed, &report)
        .expect("single-pass video dimension cover/crop");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].filename, "output.mp4");
    let out = PathBuf::from(&results[0].path);
    assert_eq!(
        out,
        th.home
            .tmp_dir()
            .join("results")
            .join(tid)
            .join("output.mp4")
    );
    assert!(out.is_file());

    let info = ffmpeg::probe_video_info(&th.home, &out);
    assert_eq!(
        (info.width, info.height),
        (Some(320), Some(180)),
        "cover-crop target must be exact"
    );
    let probe = ffmpeg_probe(&th.home, &out);
    assert!(
        probe.contains("Video: h264"),
        "dimension video must be libx264: {probe}"
    );
    assert!(
        probe.contains("Audio: aac"),
        "video dimension mode must preserve audio: {probe}"
    );

    let frame = th.dir.path().join("dim_video_frame.png");
    assert_eq!(extract_first_frame(&th.home, &out, &frame), (320, 180));
    let frame_len = fs::metadata(&frame).unwrap().len();
    assert!(
        frame_len > 5_000,
        "dimension video frame looks black / empty (PNG only {frame_len} bytes)"
    );

    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::UpscalingVideo);
    assert_no_frame_intermediates(&th.home, tid);
    assert_no_image_intermediates(&th.home);
}

/// Every actionable missing-filter message names the filter, ffmpeg and the fix.
fn assert_actionable_filter_error(err: &str) {
    assert!(
        err.contains("realesrgan"),
        "error must name the missing realesrgan filter: {err}"
    );
    assert!(err.contains("ffmpeg"), "error must mention ffmpeg: {err}");
    assert!(
        err.contains("发行包"),
        "error must tell the user to use the bundled release: {err}"
    );
}

/// Install an executable at home.ffmpeg_path() that exists but does not list
/// the realesrgan filter, so negative detection and the actionable errors can
/// be exercised for real without touching the repository tools/.
fn install_non_filter_ffmpeg_stub(home: &Home) {
    fs::create_dir_all(home.tools_dir()).expect("create tools dir");
    let target = home.ffmpeg_path();
    #[cfg(windows)]
    {
        // An unrelated Windows executable serves as a non-filter "ffmpeg": it
        // exits non-zero for "-hide_banner -filters" and lists no filters.
        let system_root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let candidate = system_root.join("System32").join("where.exe");
        assert!(
            candidate.is_file(),
            "where.exe stub source missing: {}",
            candidate.display()
        );
        copy_retrying(&candidate, &target).expect("copy non-filter ffmpeg stub");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // A script named like the platform ffmpeg that prints a filter list
        // WITHOUT realesrgan and exits 0.
        fs::write(
            &target,
            "#!/bin/sh\nprintf 'Filters:\\n  ... scale            V->V       Scale the input video size\\n'\nexit 0\n",
        )
        .expect("write non-filter ffmpeg stub");
        let mut perms = fs::metadata(&target).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&target, perms).unwrap();
    }
    assert!(target.is_file());
}

#[test]
fn image_filter_upscale_direct_png_and_jpg_with_and_without_rescale() {
    let _serial = serial();
    let th = TestHome::new();
    let tmp = th.dir.path().join("filter_ops");
    fs::create_dir_all(&tmp).expect("ops dir");

    // 4x target: the scale filter is omitted, raw model output 220 -> 880.
    let four = tmp.join("direct_4x.png");
    ffmpeg::upscale_image(&th.home, &th.input1, &four, "realesrgan-x4plus-anime", 4.0)
        .expect("direct filter upscale 4x");
    assert_eq!(ffmpeg::image_dimensions(&four).unwrap(), (880, 880));
    assert!(
        fs::metadata(&four).unwrap().len() > 100_000,
        "4x filter PNG is suspiciously small"
    );

    // 2x target: realesrgan (4x) then lanczos scale=440:440 in the same command.
    let two = tmp.join("direct_2x.png");
    ffmpeg::upscale_image(&th.home, &th.input1, &two, "realesrgan-x4plus-anime", 2.0)
        .expect("direct filter upscale 2x");
    assert_eq!(ffmpeg::image_dimensions(&two).unwrap(), (440, 440));

    // JPEG output chosen by extension, second model, 6x target: 256 -> 1536.
    let six = tmp.join("direct_6x.jpg");
    ffmpeg::upscale_image(&th.home, &th.input2, &six, "realesr-animevideov3-x4", 6.0)
        .expect("direct filter upscale 6x jpg");
    assert_eq!(ffmpeg::image_dimensions(&six).unwrap(), (1536, 1536));
    assert!(
        fs::metadata(&six).unwrap().len() > 50_000,
        "6x filter JPEG is suspiciously small"
    );

    // Missing input is rejected before any ffmpeg run and creates no output.
    let missing_out = tmp.join("missing_out.png");
    let err = ffmpeg::upscale_image(
        &th.home,
        &tmp.join("nope.jpg"),
        &missing_out,
        "realesrgan-x4plus-anime",
        2.0,
    )
    .unwrap_err();
    assert!(
        err.contains("Input file not found"),
        "unexpected error: {err}"
    );
    assert!(!missing_out.exists());
}

#[test]
fn missing_realesrgan_filter_is_actionable_and_never_falls_back_for_every_mode() {
    let _serial = serial();
    let th = TestHome::new();
    let dir = tempfile::tempdir().expect("stub home");
    let home = Home::explicit(dir.path());
    install_non_filter_ffmpeg_stub(&home);
    ffmpeg::clear_filter_cache();

    assert!(
        !ffmpeg::detect_realesrgan_filter(&home),
        "the stub must not register realesrgan"
    );
    // Negative probe results are never cached: the second call probes again and
    // still reports false for the unchanged stub (see the cache-replacement test).
    assert!(!ffmpeg::detect_realesrgan_filter(&home));

    let err = ffmpeg::require_realesrgan_filter(&home).unwrap_err();
    assert_actionable_filter_error(&err);

    // Inputs are real image/video files; only the ffmpeg filter is missing.
    let input_dir = th.dir.path().join("missing_filter_dir");
    fs::create_dir_all(&input_dir).unwrap();
    fs::copy(&th.input1, input_dir.join("a.jpg")).unwrap();
    let parsed = ParsedParams {
        model: "realesrgan-x4plus-anime".into(),
        model2: None,
        mix_ratio: 0.5,
        crop: false,
        target_scale: Some(2.0),
        final_w: None,
        final_h: None,
        output_format: "png".into(),
    };
    let rec = Recorder::new();
    let report = rec.callback();
    let input = th.input1.to_string_lossy().into_owned();
    let err = pipeline::run_single(&home, "bad00001", &input, &parsed, &report).unwrap_err();
    assert_actionable_filter_error(&err);
    let err =
        pipeline::run_files(&home, "bad00002", &[input.clone()], &parsed, &report).unwrap_err();
    assert_actionable_filter_error(&err);
    let err = pipeline::run_directory(
        &home,
        "bad00003",
        &input_dir.to_string_lossy(),
        None,
        &parsed,
        &report,
    )
    .unwrap_err();
    assert_actionable_filter_error(&err);
    let err = pipeline::run_video(
        &home,
        "bad00004",
        &th.source_video.to_string_lossy(),
        &parsed,
        &report,
    )
    .unwrap_err();
    assert_actionable_filter_error(&err);

    // Direct filter invocation too.
    let out = home.tmp_dir().join("probe").join("out.png");
    let err =
        ffmpeg::upscale_image(&home, &th.input1, &out, "realesrgan-x4plus-anime", 2.0).unwrap_err();
    assert_actionable_filter_error(&err);
    assert!(
        !out.exists(),
        "a failed filter upscale must not leave an output"
    );

    // Nothing was created for the failed tasks: no single outputs, no results.
    assert!(
        !home.tmp_dir().join("single").exists(),
        "missing filter must fail before creating single outputs"
    );
    assert!(
        !home.tmp_dir().join("results").exists(),
        "missing filter must fail before creating task results"
    );
    // No fallback stage ran: every mode failed while still preparing.
    let events = rec.events();
    assert!(
        events.iter().all(|e| e.stage == Stage::Preparing),
        "missing filter must fail during preparation without any fallback stage: {events:?}"
    );
}

#[test]
fn filter_only_pipeline_needs_no_engine_executable() {
    let _serial = serial();
    let repo_home = Home::explicit(repo_root());
    let repo_tools = repo_home.tools_dir();
    let dir = tempfile::tempdir().expect("filter-only home");
    let root = Home::explicit(dir.path());
    fs::create_dir_all(root.tools_dir()).expect("create tools dir");

    // Only ffmpeg and the models are provisioned. There is deliberately no
    // realesrgan-ncnn-vulkan engine (nor vcomp140.dll) in this app root: the
    // filter-only pipeline must not look for one.
    fs::copy(repo_home.ffmpeg_path(), root.ffmpeg_path()).expect("copy bundled ffmpeg");
    let models_link = root.models_dir();
    let repo_models = repo_tools.join("models");
    #[cfg(windows)]
    {
        let status = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&models_link)
            .arg(&repo_models)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("run cmd mklink /J for models");
        assert!(status.success(), "could not junction models");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&repo_models, &models_link).expect("create models symlink");
    }
    let _link_guard = LinkGuard(models_link.clone());

    assert!(root.ffmpeg_path().is_file());
    assert!(
        root.models_dir()
            .join("realesrgan-x4plus-anime.param")
            .is_file()
    );
    for absent in [
        "realesrgan-ncnn-vulkan.exe",
        "realesrgan-ncnn-vulkan",
        "vcomp140.dll",
    ] {
        assert!(
            !root.tools_dir().join(absent).exists(),
            "filter-only test home must not contain {absent}"
        );
    }

    // Image path: single 220x220 -> 440x440 through the filter alone.
    let parsed = image_scale(&root, "", None, 0.5, "png", 2.0);
    assert_eq!(parsed.model, "realesrgan-x4plus-anime");
    let rec = Recorder::new();
    let report = rec.callback();
    let results = pipeline::run_single(
        &root,
        "f11e0001",
        &repo_home
            .root
            .join("test-data")
            .join("input.jpg")
            .to_string_lossy(),
        &parsed,
        &report,
    )
    .expect("single image upscale must work without any engine executable");
    assert_eq!(results.len(), 1);
    let out = PathBuf::from(&results[0].path);
    assert_eq!(ffmpeg::image_dimensions(&out).unwrap(), (440, 440));
    assert_done(&rec.events());
    assert_no_image_intermediates(&root);

    // Batch path in the same engine-less root.
    let input_dir = dir.path().join("inputs");
    fs::create_dir_all(&input_dir).unwrap();
    fs::copy(
        repo_home.root.join("test-data").join("input2.jpg"),
        input_dir.join("b.jpg"),
    )
    .unwrap();
    let parsed_batch = image_dim(
        &root,
        "realesr-animevideov3",
        None,
        0.5,
        "jpg",
        300,
        200,
        false,
    );
    let rec_batch = Recorder::new();
    let report_batch = rec_batch.callback();
    let batch = pipeline::run_directory(
        &root,
        "f11e0002",
        &input_dir.to_string_lossy(),
        None,
        &parsed_batch,
        &report_batch,
    )
    .expect("directory upscale must work without any engine executable");
    assert_eq!(batch.len(), 1);
    // Naming keeps the requested box (b_300x200.jpg); contain output is the
    // fitted even size: 256x256 into 300x200 -> effective scale 200/256 -> 200x200.
    assert_eq!(batch[0].filename, "b_300x200.jpg");
    assert_eq!(
        ffmpeg::image_dimensions(Path::new(&batch[0].path)).unwrap(),
        (200, 200)
    );
    assert_done(&rec_batch.events());
}

#[test]
fn missing_ffmpeg_binary_is_also_an_actionable_error() {
    let _serial = serial();
    let dir = tempfile::tempdir().expect("empty home");
    let home = Home::explicit(dir.path());
    ffmpeg::clear_filter_cache();
    assert!(!ffmpeg::detect_realesrgan_filter(&home));
    let err = ffmpeg::require_realesrgan_filter(&home).unwrap_err();
    assert!(
        err.contains("ffmpeg"),
        "missing ffmpeg error must name ffmpeg: {err}"
    );
    assert!(
        err.contains("发行包"),
        "missing ffmpeg error must be actionable: {err}"
    );
}

// ---------------------------------------------------------------------------
// Hardening regression tests (task-10): formats, alpha, GPU serialisation,
// cache invalidation, blend output format and model-name escaping
// ---------------------------------------------------------------------------

fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF
}

fn is_png_file(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
}

fn run_single_png(th: &TestHome, input: &Path, parsed: &ParsedParams, tid: &str) -> PathBuf {
    let rec = Recorder::new();
    let report = rec.callback();
    let results = pipeline::run_single(&th.home, tid, &input.to_string_lossy(), parsed, &report)
        .unwrap_or_else(|e| panic!("run_single({tid}) failed: {e}"));
    assert_eq!(results.len(), 1);
    let events = rec.events();
    assert_done(&events);
    assert_no_image_intermediates(&th.home);
    PathBuf::from(&results[0].path)
}

/// Copy over an existing executable. On Windows a just-executed ffmpeg.exe can
/// stay briefly locked (sharing/antivirus scan); retry instead of failing a
/// legitimate same-path replacement scenario on that transient condition.
fn copy_retrying(source: &Path, destination: &Path) -> std::io::Result<u64> {
    let mut last_error = None;
    for attempt in 0..40 {
        match fs::copy(source, destination) {
            Ok(bytes) => return Ok(bytes),
            Err(error) => {
                last_error = Some(error);
                if attempt + 1 < 40 {
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
        }
    }
    Err(last_error.expect("at least one copy attempt"))
}

fn copy_real_ffmpeg(home: &Home) {
    let repo_home = Home::explicit(repo_root());
    fs::create_dir_all(home.tools_dir()).expect("create tools dir");
    copy_retrying(&repo_home.ffmpeg_path(), &home.ffmpeg_path())
        .expect("copy bundled ffmpeg into test home");
}

/// Assert the four vertical alpha/RGB bands of the embedded 32x16 fixture
/// survived a pipeline pass: RGBA output, exact geometry, alpha 255/0/128/64
/// within tolerance at each band centre, red opaque band and blue half-alpha
/// band remain recognisable, and alpha extrema still span transparent->opaque.
fn assert_decoded_alpha_bands(
    png: &DecodedPng,
    width: usize,
    height: usize,
    tolerance: u8,
    context: &str,
) {
    assert_eq!(png.width, width, "{context}: width");
    assert_eq!(png.height, height, "{context}: height");
    assert_eq!(
        png.channels, 4,
        "{context}: output must keep the alpha channel (RGBA PNG)"
    );
    let expected = [255u8, 0, 128, 64];
    let band_w = width / 4;
    let y = height / 2;
    for (band, &expected_alpha) in expected.iter().enumerate() {
        let x = band_w / 2 + band * band_w;
        let pixel = png.rgba(x, y);
        let diff = pixel[3].abs_diff(expected_alpha);
        assert!(
            diff <= tolerance,
            "{context}: alpha at band {band} ({x},{y}) is {} (RGBA {pixel:?}), expected {expected_alpha} within {tolerance}",
            pixel[3]
        );
    }
    let red = png.rgba(band_w / 2, y);
    assert!(
        red[0] > 180 && red[1] < 110 && red[2] < 110,
        "{context}: opaque band must stay red, got {red:?}"
    );
    let blue = png.rgba(band_w / 2 + 2 * band_w, y);
    assert!(
        blue[2] > 170 && blue[0] < 110 && blue[1] < 130,
        "{context}: third band must stay blue, got {blue:?}"
    );
    let (min, max) = png.alpha_min_max();
    assert!(
        min <= tolerance,
        "{context}: output must contain transparent pixels, alpha min {min}"
    );
    assert!(
        max >= 255 - tolerance,
        "{context}: output must contain opaque pixels, alpha max {max}"
    );
}

/// Alpha through two model passes + overlay blend at 0.5. Both models produce
/// the same RGBA band alphas; the overlay blend keeps the alpha plane: bands
/// stay opaque (~255), transparent (~0), half (~128) or a visible intermediate
/// (the 64 band is blended, not flattened to 0/255). The key regression is that
/// the output still has an alpha channel and non-trivial transparency.
fn assert_dual_model_alpha(png: &DecodedPng, width: usize, height: usize, context: &str) {
    assert_eq!(
        (png.width, png.height, png.channels),
        (width, height, 4),
        "{context}: dimensions/RGBA"
    );
    let band_w = width / 4;
    let y = height / 2;
    let opaque = png.alpha_at(band_w / 2, y);
    let transparent = png.alpha_at(band_w / 2 + band_w, y);
    let half = png.alpha_at(band_w / 2 + 2 * band_w, y);
    let quarter = png.alpha_at(band_w / 2 + 3 * band_w, y);
    assert!(opaque >= 250, "{context}: opaque band alpha {opaque}");
    assert!(
        transparent <= 3,
        "{context}: transparent band alpha {transparent}"
    );
    assert!(
        (118..=138).contains(&half),
        "{context}: alpha-128 band after overlay blend = {half}"
    );
    assert!(
        (24..=80).contains(&quarter),
        "{context}: partial-alpha band after overlay blend = {quarter} (must stay a visible partial alpha)"
    );
    let (min, max) = png.alpha_min_max();
    assert!(
        min <= 3 && max >= 250,
        "{context}: alpha extrema ({min},{max})"
    );
}

/// 32x16 cover into 100x100: staged 200x100 (bands 255/0/128/64), centre crop
/// keeps staged x 50..150 -> bands 1 (alpha 0) and 2 (alpha 128).
fn assert_cover_crop_alpha(png: &DecodedPng, context: &str) {
    assert_eq!(
        (png.width, png.height, png.channels),
        (100, 100, 4),
        "{context}: 100x100 RGBA crop"
    );
    let left = png.alpha_at(25, 50);
    let right = png.alpha_at(75, 50);
    assert!(
        left <= 3,
        "{context}: cropped left band alpha {left} should be ~0"
    );
    assert!(
        right.abs_diff(128) <= 3,
        "{context}: cropped right band alpha {right} should be ~128"
    );
    let (min, max) = png.alpha_min_max();
    assert!(
        min <= 3,
        "{context}: crop should keep transparent pixels (min {min})"
    );
    // Half-transparent band stays around 128; the crop boundary can overshoot
    // slightly due to the filter/scale ringing (observed max 142 on Windows).
    assert!(
        (115..=150).contains(&max),
        "{context}: crop should keep half-transparent pixels (max {max})"
    );
}

#[test]
fn embedded_png_decoder_reads_fixture_pixels_and_rgb_outputs() {
    let _serial = serial();
    let rgba = decode_png(&decode_b64(FIXTURE_ALPHA_PNG_B64)).expect("decode embedded alpha.png");
    assert_eq!((rgba.width, rgba.height, rgba.channels), (32, 16, 4));
    let expected_alpha = [255u8, 0, 128, 64];
    let expected_rgb = [
        [230u8, 40, 20],
        [20, 200, 60],
        [30, 70, 220],
        [240, 210, 30],
    ];
    for band in 0..4 {
        let pixel = rgba.rgba(band * 8 + 4, 8);
        assert_eq!(pixel[3], expected_alpha[band], "band {band} alpha");
        assert_eq!(&pixel[..3], &expected_rgb[band], "band {band} rgb");
    }
    assert_eq!(rgba.alpha_min_max(), (0, 255));

    let rgb = decode_png(&decode_b64(FIXTURE_SMALL_PNG_B64)).expect("decode embedded small.png");
    assert_eq!((rgb.width, rgb.height, rgb.channels), (16, 12, 3));
    assert_eq!(rgb.rgba(0, 0), [10, 20, 40, 255]);
    assert_eq!(
        rgb.rgba(15, 11),
        [10 + 15 * 14, 20 + 11 * 18, (40 + (15 + 11) * 6) as u8, 255]
    );

    // Truncated/garbage PNG input is a clean error, not a panic.
    assert!(decode_png(b"not a png").is_err());
    assert!(decode_png(&decode_b64(FIXTURE_ALPHA_PNG_B64)[..40]).is_err());
}

#[test]
fn alpha_png_pipeline_2x_4x_contain_cover_and_dual_model_keep_alpha() {
    let _serial = serial();
    let th = TestHome::new();
    let fx = Fixtures::new(th.dir.path());
    let input = fx.path("alpha.png");
    assert_eq!(ffmpeg::image_dimensions(&input).unwrap(), (32, 16));

    // 2x: 32x16 RGBA -> 64x32 RGBA.
    let parsed = image_scale(&th.home, "", None, 0.5, "png", 2.0);
    let out = run_single_png(&th, &input, &parsed, "a1a10001");
    let png = decode_png(&fs::read(&out).unwrap()).expect("decode PNG 2x output");
    assert_decoded_alpha_bands(&png, 64, 32, 2, "RGBA PNG 2x");

    // 4x: raw model output 128x64 RGBA.
    let parsed = image_scale(&th.home, "", None, 0.5, "png", 4.0);
    let out = run_single_png(&th, &input, &parsed, "a1a10002");
    let png = decode_png(&fs::read(&out).unwrap()).expect("decode PNG 4x output");
    assert_decoded_alpha_bands(&png, 128, 64, 2, "RGBA PNG 4x");

    // Dimension contain: 32x16 into 120x100 -> effective scale 3.75 -> 120x60.
    let parsed = image_dim(&th.home, "", None, 0.5, "png", 120, 100, false);
    let out = run_single_png(&th, &input, &parsed, "a1a10003");
    assert_eq!(ffmpeg::image_dimensions(&out).unwrap(), (120, 60));
    let png = decode_png(&fs::read(&out).unwrap()).expect("decode PNG contain output");
    assert_decoded_alpha_bands(&png, 120, 60, 2, "RGBA PNG contain");

    // Dimension cover+crop: 32x16 into 100x100 -> staged 200x100, centre crop 100x100.
    let parsed = image_dim(&th.home, "", None, 0.5, "png", 100, 100, true);
    let out = run_single_png(&th, &input, &parsed, "a1a10004");
    let png = decode_png(&fs::read(&out).unwrap()).expect("decode PNG cover output");
    assert_cover_crop_alpha(&png, "RGBA PNG cover/crop");

    // Dual model blend (0.5) of two filter passes keeps the alpha channel.
    let parsed = image_scale(
        &th.home,
        "realesrgan-x4plus-anime",
        Some("spanv2"),
        0.5,
        "png",
        2.0,
    );
    let out = run_single_png(&th, &input, &parsed, "a1a10005");
    let png = decode_png(&fs::read(&out).unwrap()).expect("decode PNG dual-model output");
    assert_dual_model_alpha(&png, 64, 32, "RGBA PNG dual-model blend");

    // ratio=1.0 dual-model with JPEG output: alpha is flattened by the real JPEG
    // encoder (never PNG bytes behind a .jpg name), geometry preserved.
    let parsed_jpg = image_scale(
        &th.home,
        "realesrgan-x4plus-anime",
        Some("spanv2"),
        1.0,
        "jpg",
        2.0,
    );
    let out = run_single_png(&th, &input, &parsed_jpg, "a1a10006");
    assert_eq!(out.extension().and_then(|e| e.to_str()), Some("jpg"));
    let bytes = fs::read(&out).unwrap();
    assert!(
        is_jpeg(&bytes) && !is_png_file(&bytes),
        "RGBA PNG -> JPEG must encode as real JPEG"
    );
    assert_eq!(ffmpeg::image_dimensions(&out).unwrap(), (64, 32));
}

#[test]
fn alpha_webp_pipeline_2x_4x_contain_cover_and_dual_model_keep_alpha() {
    let _serial = serial();
    let th = TestHome::new();
    let fx = Fixtures::new(th.dir.path());
    // Lossy RGBA WebP decodes to yuva420p; its alpha plane must survive the
    // filter's RGBA path and every pipeline geometry/blend stage.
    let input = fx.path("alpha_lossy.webp");
    assert_eq!(ffmpeg::image_dimensions(&input).unwrap(), (32, 16));

    let parsed = image_scale(&th.home, "", None, 0.5, "png", 2.0);
    let out = run_single_png(&th, &input, &parsed, "a2a20001");
    let png = decode_png(&fs::read(&out).unwrap()).expect("decode WebP 2x output");
    assert_decoded_alpha_bands(&png, 64, 32, 2, "transparent WebP 2x");

    let parsed = image_scale(&th.home, "", None, 0.5, "png", 4.0);
    let out = run_single_png(&th, &input, &parsed, "a2a20002");
    let png = decode_png(&fs::read(&out).unwrap()).expect("decode WebP 4x output");
    assert_decoded_alpha_bands(&png, 128, 64, 2, "transparent WebP 4x");

    let parsed = image_dim(&th.home, "", None, 0.5, "png", 120, 100, false);
    let out = run_single_png(&th, &input, &parsed, "a2a20003");
    let png = decode_png(&fs::read(&out).unwrap()).expect("decode WebP contain output");
    assert_decoded_alpha_bands(&png, 120, 60, 2, "transparent WebP contain");

    let parsed = image_dim(&th.home, "", None, 0.5, "png", 100, 100, true);
    let out = run_single_png(&th, &input, &parsed, "a2a20004");
    let png = decode_png(&fs::read(&out).unwrap()).expect("decode WebP cover output");
    assert_cover_crop_alpha(&png, "transparent WebP cover/crop");

    let parsed = image_scale(
        &th.home,
        "realesrgan-x4plus-anime",
        Some("spanv2"),
        0.5,
        "png",
        2.0,
    );
    let out = run_single_png(&th, &input, &parsed, "a2a20005");
    let png = decode_png(&fs::read(&out).unwrap()).expect("decode WebP dual-model output");
    assert_dual_model_alpha(&png, 64, 32, "transparent WebP dual-model blend");

    // Lossless WebP decodes to argb (another alpha pixel format through the filter).
    let lossless = fx.path("alpha_lossless.webp");
    let parsed = image_scale(&th.home, "", None, 0.5, "png", 4.0);
    let out = run_single_png(&th, &lossless, &parsed, "a2a20006");
    let png = decode_png(&fs::read(&out).unwrap()).expect("decode lossless WebP 4x output");
    assert_decoded_alpha_bands(&png, 128, 64, 2, "lossless transparent WebP 4x");
}

#[test]
fn tiff_inputs_are_accepted_for_scale_dimensions_multipage_and_directory() {
    let _serial = serial();
    let th = TestHome::new();
    let fx = Fixtures::new(th.dir.path());
    let probe = fx.path("probe.tiff");
    let multi = fx.path("multi.tiff");
    // Real TIFF headers are parsed from the first IFD (24x18 and first page 20x12).
    assert_eq!(
        ffmpeg::image_dimensions(&probe).expect("probe.tiff dimensions"),
        (24, 18)
    );
    assert_eq!(
        ffmpeg::image_dimensions(&multi).expect("multi.tiff first page"),
        (20, 12)
    );
    // .TIFF extension is accepted case-insensitively.
    let upper = fx.dir.join("UPPER.TIFF");
    fs::copy(&probe, &upper).unwrap();
    assert_eq!(ffmpeg::image_dimensions(&upper).unwrap(), (24, 18));

    // 4x scale through the filter (24x18 -> 96x72).
    let parsed4 = image_scale(&th.home, "", None, 0.5, "png", 4.0);
    let out = run_single_png(&th, &probe, &parsed4, "71ff0001");
    assert_eq!(ffmpeg::image_dimensions(&out).unwrap(), (96, 72));
    assert!(
        fs::metadata(&out).unwrap().len() > 10_000,
        "4x TIFF output looks empty"
    );

    // 2x scale with uppercase .TIFF extension (24x18 -> 48x36).
    let parsed2 = image_scale(&th.home, "", None, 0.5, "png", 2.0);
    let out = run_single_png(&th, &upper, &parsed2, "71ff0002");
    assert_eq!(ffmpeg::image_dimensions(&out).unwrap(), (48, 36));

    // Dimension contain: 24x18 into 80x40 -> effective 40/18 = 2.222 -> 52x40.
    let parsed = image_dim(&th.home, "", None, 0.5, "png", 80, 40, false);
    let out = run_single_png(&th, &probe, &parsed, "71ff0003");
    assert_eq!(ffmpeg::image_dimensions(&out).unwrap(), (52, 40));

    // Dimension cover/crop: 24x18 into 80x40 -> mid 80x60 -> crop 80x40.
    let parsed = image_dim(&th.home, "", None, 0.5, "png", 80, 40, true);
    let out = run_single_png(&th, &probe, &parsed, "71ff0004");
    assert_eq!(ffmpeg::image_dimensions(&out).unwrap(), (80, 40));

    // Multi-page TIFF: ffmpeg decodes the first page (20x12) -> 40x24 at 2x.
    let out = run_single_png(&th, &multi, &parsed2, "71ff0005");
    assert_eq!(ffmpeg::image_dimensions(&out).unwrap(), (40, 24));

    // Directory batch over .tiff / .TIFF inputs, sorted by file name.
    let dir_in = th.dir.path().join("tiff_dir_in");
    let dir_out = th.dir.path().join("tiff_dir_out");
    fs::create_dir_all(&dir_in).unwrap();
    fs::copy(&probe, dir_in.join("a.tiff")).unwrap();
    fs::copy(&multi, dir_in.join("b.TIFF")).unwrap();
    fs::write(dir_in.join("notes.txt"), b"ignored").unwrap();
    let rec = Recorder::new();
    let report = rec.callback();
    let results = pipeline::run_directory(
        &th.home,
        "71ff0006",
        &dir_in.to_string_lossy(),
        Some(&dir_out.to_string_lossy()),
        &parsed2,
        &report,
    )
    .expect("directory with TIFF inputs");
    assert_eq!(results.len(), 2, "only .tiff/.TIFF files are processed");
    assert_eq!(results[0].filename, "a_x2.png");
    assert_eq!(results[1].filename, "b_x2.png");
    assert_eq!(
        ffmpeg::image_dimensions(Path::new(&results[0].path)).unwrap(),
        (48, 36)
    );
    assert_eq!(
        ffmpeg::image_dimensions(Path::new(&results[1].path)).unwrap(),
        (40, 24)
    );
    let events = rec.events();
    assert_done(&events);
    assert_no_image_intermediates(&th.home);
}

#[test]
fn video_single_pass_mov_keeps_audio_h264_and_filter_path() {
    let _serial = serial();
    let th = TestHome::new();
    assert!(
        ffmpeg::detect_realesrgan_filter(&th.home),
        "bundled ffmpeg must register realesrgan for the MOV test"
    );
    let clip = th.dir.path().join("short_mov_src.mp4");
    make_clip(
        &th.home,
        &th.source_video,
        &clip,
        &["-t", "0.45", "-c", "copy", "-movflags", "+faststart"],
    );

    // output_format=mov through the real single-pass filter pipeline (scale 2x).
    let parsed = validate(
        &th.home,
        OutputKind::Video,
        "",
        None,
        0.5,
        "mov",
        Some(2.0),
        None,
        None,
        false,
    );
    assert_eq!(parsed.output_format, "mov");
    let rec = Recorder::new();
    let report = rec.callback();
    let tid = "e1e1e1e4";
    let results = pipeline::run_video(&th.home, tid, &clip.to_string_lossy(), &parsed, &report)
        .expect("single-pass MOV video upscale");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].filename, "output.mov");
    let out = PathBuf::from(&results[0].path);
    assert_eq!(
        out,
        th.home
            .tmp_dir()
            .join("results")
            .join(tid)
            .join("output.mov")
    );
    assert!(out.is_file(), "MOV output missing: {}", out.display());

    let bytes = fs::read(&out).unwrap();
    assert!(
        bytes.len() > 50_000,
        "MOV output suspiciously small ({} bytes)",
        bytes.len()
    );
    assert_eq!(
        &bytes[4..8],
        b"ftyp",
        "MOV output must be an ISO-BMFF container starting with a ftyp box"
    );

    let info = ffmpeg::probe_video_info(&th.home, &out);
    assert_eq!(
        (info.width, info.height),
        (Some(1280), Some(960)),
        "MOV upscaled dimensions"
    );
    assert!(
        (info.fps - 23.98).abs() < 0.05,
        "MOV frame rate must stay close to source: {}",
        info.fps
    );
    let probe = ffmpeg_probe(&th.home, &out);
    assert!(
        probe.contains("Video: h264"),
        "MOV output must be libx264: {probe}"
    );
    assert!(
        probe.contains("Audio: aac"),
        "MOV output must preserve the source audio: {probe}"
    );
    assert!(
        probe.contains("1280x960"),
        "ffmpeg probe must see the MOV dimensions: {probe}"
    );

    let frame = th.dir.path().join("mov_frame.png");
    assert_eq!(extract_first_frame(&th.home, &out, &frame), (1280, 960));
    assert!(
        fs::metadata(&frame).unwrap().len() > 50_000,
        "MOV first frame looks black / empty"
    );

    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::UpscalingVideo);
    assert!(
        events
            .iter()
            .any(|e| e.stage == Stage::UpscalingVideo && e.progress >= 2 && e.progress <= 99),
        "ffmpeg -progress must drive UpscalingVideo progress for MOV: {events:?}"
    );
    assert_no_frame_intermediates(&th.home, tid);
    assert_no_image_intermediates(&th.home);
}

#[test]
fn video_single_pass_dimension_contain_fits_inside_target() {
    let _serial = serial();
    let th = TestHome::new();
    assert!(
        ffmpeg::detect_realesrgan_filter(&th.home),
        "bundled ffmpeg must register realesrgan for the video contain test"
    );
    let clip = th.dir.path().join("short_contain_src.mp4");
    make_clip(
        &th.home,
        &th.source_video,
        &clip,
        &["-t", "0.45", "-c", "copy", "-movflags", "+faststart"],
    );

    // 640x480 into 320x180 contain: effective scale min(0.5, 0.375) = 0.375
    // -> final even size 240x180 (does not fill the 16:9 box, no crop).
    let parsed = validate(
        &th.home,
        OutputKind::Video,
        "",
        None,
        0.5,
        "mp4",
        None,
        Some(320),
        Some(180),
        false,
    );
    let rec = Recorder::new();
    let report = rec.callback();
    let tid = "e1e1e1e5";
    let results = pipeline::run_video(&th.home, tid, &clip.to_string_lossy(), &parsed, &report)
        .expect("single-pass video dimension contain");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].filename, "output.mp4");
    let out = PathBuf::from(&results[0].path);
    assert_eq!(
        out,
        th.home
            .tmp_dir()
            .join("results")
            .join(tid)
            .join("output.mp4")
    );
    assert!(out.is_file());

    let info = ffmpeg::probe_video_info(&th.home, &out);
    assert_eq!(
        (info.width, info.height),
        (Some(240), Some(180)),
        "contain target must be exact"
    );
    let probe = ffmpeg_probe(&th.home, &out);
    assert!(
        probe.contains("Video: h264"),
        "contain video must be libx264: {probe}"
    );
    assert!(
        probe.contains("Audio: aac"),
        "contain video must preserve audio: {probe}"
    );
    assert!(
        probe.contains("240x180"),
        "probe must see the contained dimensions: {probe}"
    );

    let frame = th.dir.path().join("contain_video_frame.png");
    assert_eq!(extract_first_frame(&th.home, &out, &frame), (240, 180));
    let frame_len = fs::metadata(&frame).unwrap().len();
    assert!(
        frame_len > 4_000,
        "contain video frame looks black / empty (PNG only {frame_len} bytes)"
    );

    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::UpscalingVideo);
    assert!(
        events
            .iter()
            .any(|e| e.stage == Stage::UpscalingVideo && e.progress >= 2 && e.progress <= 99),
        "ffmpeg -progress must drive UpscalingVideo progress: {events:?}"
    );
    assert_no_frame_intermediates(&th.home, tid);
    assert_no_image_intermediates(&th.home);
}

#[test]
fn dual_model_dimension_contain_and_cover_crop_work_with_ratio_one_jpeg() {
    let _serial = serial();
    let th = TestHome::new();

    // Dimension contain with two models at ratio 0.5: 220x220 into 300x200
    // fits to 200x200. Two filter passes -> blend -> contain resize.
    let parsed = image_dim(
        &th.home,
        "realesrgan-x4plus-anime",
        Some("spanv2"),
        0.5,
        "png",
        300,
        200,
        false,
    );
    let rec = Recorder::new();
    let report = rec.callback();
    let results = pipeline::run_single(
        &th.home,
        "d0b10001",
        &th.input1.to_string_lossy(),
        &parsed,
        &report,
    )
    .expect("dual-model dimension contain");
    assert_eq!(results.len(), 1);
    let out = PathBuf::from(&results[0].path);
    assert_eq!(ffmpeg::image_dimensions(&out).unwrap(), (200, 200));
    assert!(
        is_png_file(&fs::read(&out).unwrap()),
        "contain PNG result must be PNG"
    );
    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::Upscaling);
    assert_has_stage(&events, Stage::Blending);
    let last_blend = events
        .iter()
        .rposition(|e| e.stage == Stage::Blending)
        .expect("Blending");
    let last_resize = events
        .iter()
        .rposition(|e| e.stage == Stage::Resizing)
        .expect("final Resizing");
    assert!(
        last_resize > last_blend,
        "contain resize must run after the blend: {events:?}"
    );
    assert_no_image_intermediates(&th.home);

    // Dimension cover+crop with two models at ratio 1.0 and JPEG output:
    // 220x220 into 160x120 -> staged 160x160 -> true-JPEG re-encode -> crop 160x120.
    let parsed = image_dim(
        &th.home,
        "realesrgan-x4plus-anime",
        Some("realesr-animevideov3"),
        1.0,
        "jpg",
        160,
        120,
        true,
    );
    let rec = Recorder::new();
    let report = rec.callback();
    let results = pipeline::run_single(
        &th.home,
        "d0b10002",
        &th.input1.to_string_lossy(),
        &parsed,
        &report,
    )
    .expect("dual-model dimension cover/crop ratio 1.0 jpg");
    assert_eq!(results.len(), 1);
    let out = PathBuf::from(&results[0].path);
    assert_eq!(out.extension().and_then(|e| e.to_str()), Some("jpg"));
    let bytes = fs::read(&out).unwrap();
    assert!(
        is_jpeg(&bytes) && !is_png_file(&bytes),
        "cover result must be real JPEG bytes"
    );
    assert_eq!(
        ffmpeg::image_dimensions(&out).unwrap(),
        (160, 120),
        "cover crop target"
    );
    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::Blending);
    let last_blend = events
        .iter()
        .rposition(|e| e.stage == Stage::Blending)
        .expect("Blending");
    let last_resize = events
        .iter()
        .rposition(|e| e.stage == Stage::Resizing)
        .expect("final Resizing");
    assert!(
        last_resize > last_blend,
        "cover crop must run after the blend: {events:?}"
    );
    assert_no_image_intermediates(&th.home);
}

#[test]
fn dual_model_ratio_one_jpeg_outputs_real_jpeg_bytes_single_batch_and_direct() {
    let _serial = serial();
    let th = TestHome::new();
    let fx = Fixtures::new(th.dir.path());

    // Direct ffmpeg::blend pass-through with different source/output extensions
    // must re-encode instead of copying PNG bytes under a .jpg name.
    let small_png = fx.path("small.png"); // 16x12 RGB PNG
    let alpha_png = fx.path("alpha.png"); // 32x16 RGBA PNG
    let tmp = th.dir.path().join("m1_direct");
    fs::create_dir_all(&tmp).unwrap();
    let one = tmp.join("from_png_ratio1.jpg");
    ffmpeg::blend(&th.home, &small_png, &alpha_png, &one, 1.0).expect("blend ratio 1 PNG -> jpg");
    let one_bytes = fs::read(&one).unwrap();
    assert!(
        is_jpeg(&one_bytes) && !is_png_file(&one_bytes),
        "ratio 1 PNG->jpg must be real JPEG"
    );
    assert_eq!(
        ffmpeg::image_dimensions(&one).unwrap(),
        (32, 16),
        "ratio 1 selects B (alpha.png)"
    );
    let zero = tmp.join("from_png_ratio0.jpg");
    ffmpeg::blend(&th.home, &small_png, &alpha_png, &zero, 0.0).expect("blend ratio 0 PNG -> jpg");
    let zero_bytes = fs::read(&zero).unwrap();
    assert!(
        is_jpeg(&zero_bytes) && !is_png_file(&zero_bytes),
        "ratio 0 PNG->jpg must be real JPEG"
    );
    assert_eq!(
        ffmpeg::image_dimensions(&zero).unwrap(),
        (16, 12),
        "ratio 0 selects A (small.png)"
    );

    // Single image: two model passes -> ratio 1.0 pass-through -> .jpg result.
    let parsed = image_scale(
        &th.home,
        "realesrgan-x4plus-anime",
        Some("realesr-animevideov3"),
        1.0,
        "jpg",
        2.0,
    );
    let rec = Recorder::new();
    let report = rec.callback();
    let results = pipeline::run_single(
        &th.home,
        "b1000001",
        &th.input1.to_string_lossy(),
        &parsed,
        &report,
    )
    .expect("single dual-model ratio 1.0 jpg");
    assert_eq!(results.len(), 1);
    let out = PathBuf::from(&results[0].path);
    assert_eq!(out.extension().and_then(|e| e.to_str()), Some("jpg"));
    assert!(
        results[0].filename.ends_with(".jpg"),
        "single filename: {}",
        results[0].filename
    );
    let bytes = fs::read(&out).unwrap();
    assert!(
        is_jpeg(&bytes) && !is_png_file(&bytes),
        "single ratio 1.0 jpg must be real JPEG bytes"
    );
    assert_eq!(ffmpeg::image_dimensions(&out).unwrap(), (440, 440));
    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::Blending);
    assert_no_image_intermediates(&th.home);

    // Batch: same parameters, result named input_x2.jpg with real JPEG bytes.
    let files = vec![th.input1.to_string_lossy().into_owned()];
    let rec_batch = Recorder::new();
    let report_batch = rec_batch.callback();
    let batch = pipeline::run_files(&th.home, "b1000002", &files, &parsed, &report_batch)
        .expect("batch dual-model ratio 1.0 jpg");
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].filename, "input_x2.jpg");
    let batch_out = PathBuf::from(&batch[0].path);
    assert_eq!(batch_out.extension().and_then(|e| e.to_str()), Some("jpg"));
    let batch_bytes = fs::read(&batch_out).unwrap();
    assert!(
        is_jpeg(&batch_bytes) && !is_png_file(&batch_bytes),
        "batch ratio 1.0 jpg must be real JPEG bytes"
    );
    assert_eq!(ffmpeg::image_dimensions(&batch_out).unwrap(), (440, 440));
    let batch_events = rec_batch.events();
    assert_done(&batch_events);
    assert_has_stage(&batch_events, Stage::Blending);
    assert_no_image_intermediates(&th.home);
}

#[test]
fn filter_probe_cache_reprobes_after_same_path_ffmpeg_is_replaced() {
    let _serial = serial();
    let dir = tempfile::tempdir().expect("cache home");
    let home = Home::explicit(dir.path());
    install_non_filter_ffmpeg_stub(&home);
    ffmpeg::clear_filter_cache();

    // Wrong ffmpeg at the path: negative detection is never cached and every
    // entry point reports the actionable missing-filter error.
    assert!(
        !ffmpeg::detect_realesrgan_filter(&home),
        "stub must be detected as non-filter ffmpeg"
    );
    assert!(
        !ffmpeg::detect_realesrgan_filter(&home),
        "negative probes are not cached"
    );
    assert_actionable_filter_error(&ffmpeg::require_realesrgan_filter(&home).unwrap_err());

    // Put the correct bundled ffmpeg at the SAME path, without clearing the cache:
    // detection must re-probe and succeed; require must allow tasks again.
    copy_real_ffmpeg(&home);
    assert!(
        ffmpeg::detect_realesrgan_filter(&home),
        "replacing the wrong ffmpeg at the same path must be re-probed (not stuck false until restart)"
    );
    assert!(
        ffmpeg::require_realesrgan_filter(&home).is_ok(),
        "require must pass after fixing ffmpeg in place"
    );
    // The positive result is now cached; a repeated lookup is still true.
    assert!(ffmpeg::detect_realesrgan_filter(&home));

    // Overwrite the cached good binary with a non-filter stub at the same path:
    // the cached positive must be invalidated by the file fingerprint change.
    install_non_filter_ffmpeg_stub(&home);
    assert!(
        !ffmpeg::detect_realesrgan_filter(&home),
        "positive cache must be invalidated when the ffmpeg file is replaced in place"
    );
    assert_actionable_filter_error(&ffmpeg::require_realesrgan_filter(&home).unwrap_err());

    // And putting the real ffmpeg back succeeds again without any cache clear/restart.
    copy_real_ffmpeg(&home);
    assert!(ffmpeg::detect_realesrgan_filter(&home));
    assert!(ffmpeg::require_realesrgan_filter(&home).is_ok());
}

#[test]
fn real_upscale_calls_are_serialized_by_the_gpu_lock() {
    let _serial = serial();
    let th = TestHome::new();
    let fx = Fixtures::new(th.dir.path());
    let input = fx.path("small.png"); // 16x12 RGB gradient

    // Warm the positive filter-probe cache before measuring inference slots.
    ffmpeg::clear_filter_cache();
    assert!(
        ffmpeg::detect_realesrgan_filter(&th.home),
        "bundled ffmpeg must register realesrgan"
    );
    ffmpeg::reset_gpu_inference_diagnostics();

    // Two real upscale_image calls start at the same instant and each runs a
    // real ffmpeg filter child. The process-wide GPU_LOCK must serialise them:
    // never more than one inference critical section may be active at once.
    let barrier = Arc::new(Barrier::new(3));
    let mut handles = Vec::new();
    for index in 0..2 {
        let home = th.home.clone();
        let input = input.clone();
        let out = th.dir.path().join(format!("serialized_{index}.png"));
        let barrier = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || -> PathBuf {
            barrier.wait();
            ffmpeg::upscale_image(&home, &input, &out, "realesrgan-x4plus-anime", 2.0)
                .map(|_| out)
                .unwrap_or_else(|e| panic!("concurrent upscale_image {index} failed: {e}"))
        }));
    }
    barrier.wait();
    let mut outputs = Vec::new();
    for handle in handles {
        outputs.push(handle.join().expect("GPU serialisation worker panicked"));
    }
    let (active, max_observed, total) = ffmpeg::gpu_inference_diagnostics();
    assert_eq!(
        active, 0,
        "no inference section may stay active after both calls"
    );
    assert_eq!(
        total, 2,
        "both real upscale_image calls must enter the GPU section"
    );
    assert_eq!(
        max_observed, 1,
        "two real upscale_image calls overlapped inside the GPU section (max observed {max_observed})"
    );
    for out in &outputs {
        assert_eq!(
            ffmpeg::image_dimensions(out).unwrap(),
            (32, 24),
            "2x of 16x12"
        );
    }
    assert_no_image_intermediates(&th.home);
}

#[test]
fn model_stems_with_filtergraph_special_characters_run_through_the_filter() {
    let _serial = serial();
    let repo_home = Home::explicit(repo_root());
    let dir = tempfile::tempdir().expect("special model home");
    let home = Home::explicit(dir.path());
    copy_real_ffmpeg(&home);

    // A real model pair whose on-disk stem contains comma, semicolon, brackets
    // and a single quote: all legal Windows file-name characters, all special
    // to the ffmpeg filtergraph. One-level escaping would truncate or split it.
    let stem = "my,model;x[y]'z";
    let models = home.models_dir();
    fs::create_dir_all(&models).unwrap();
    let source_models = repo_home.models_dir();
    for ext in [".param", ".bin"] {
        let source = source_models.join(format!("realesr-animevideov3-x4{ext}"));
        assert!(
            source.is_file(),
            "required model asset missing: {}",
            source.display()
        );
        fs::copy(&source, models.join(format!("{stem}{ext}"))).expect("copy renamed model pair");
    }
    let parsed = image_scale(&home, stem, None, 0.5, "png", 2.0);
    assert_eq!(
        parsed.model, stem,
        "the stem must be resolved intact, not collapsed or truncated"
    );

    let work = dir.path().join("input");
    fs::create_dir_all(&work).unwrap();
    let input = work.join("small.png");
    write_fixture(&input, FIXTURE_SMALL_PNG_B64);

    let rec = Recorder::new();
    let report = rec.callback();
    let results = pipeline::run_single(
        &home,
        "5eec0001",
        &input.to_string_lossy(),
        &parsed,
        &report,
    )
    .expect("special-character model stem must work with two-level filter escaping");
    assert_eq!(results.len(), 1);
    let out = PathBuf::from(&results[0].path);
    assert_eq!(
        ffmpeg::image_dimensions(&out).unwrap(),
        (32, 24),
        "16x12 at 2x through the renamed model"
    );
    assert_done(&rec.events());
    assert_no_image_intermediates(&home);
}

// ---------------------------------------------------------------------------
// Failure safety (task-13): unique-temp-then-commit, old-result protection,
// no half output.<fmt>, temp cleanup — fault-injected with real ffmpeg.
// ---------------------------------------------------------------------------

/// Names in `dir` that look like an uncommitted temp (contain ".part.").
fn part_leftovers(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.contains(".part.") {
                out.push(name);
            }
        }
    }
    out.sort();
    out
}

fn sorted_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Cut an ISO-BMFF file just inside its mdat box, keeping ftyp+moov intact.
/// ffmpeg can open/demux it but fails mid-decode after creating the output, so
/// it deterministically exercises the "half output left behind" path with a
/// real ffmpeg rather than a fake executable.
fn truncate_inside_mdat(bytes: &[u8]) -> Vec<u8> {
    let mut pos = 0usize;
    while pos + 8 <= bytes.len() {
        let size = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let ty = &bytes[pos + 4..pos + 8];
        if ty == b"mdat" {
            let cut = (pos + 16).min(bytes.len());
            return bytes[..cut].to_vec();
        }
        if size == 0 {
            break;
        }
        pos += size;
    }
    // Fallback (unexpected layout): keep the head and drop the tail.
    bytes[..bytes.len() / 2].to_vec()
}

#[test]
fn failed_image_run_keeps_existing_result_bytes_and_leaves_no_temp() {
    let _serial = serial();
    let th = TestHome::new();

    // Corrupt image: accepted extension, unreadable header -> the upscale fails
    // before any ffmpeg writes. That is exactly the case where the old code
    // deleted an existing same-name result in a custom output dir (L-3).
    let corrupt = th.dir.path().join("corrupt.png");
    fs::write(&corrupt, b"this is definitely not a decodable png image").unwrap();

    // (a) scale mode, directory with a custom output directory.
    let in_dir = th.dir.path().join("fs_in");
    let out_dir = th.dir.path().join("fs_out");
    fs::create_dir_all(&in_dir).unwrap();
    fs::create_dir_all(&out_dir).unwrap();
    fs::copy(&corrupt, in_dir.join("corrupt.png")).unwrap();
    let old_scale = out_dir.join("corrupt_x2.png");
    let old_scale_bytes = b"PRE-EXISTING-SCALE-RESULT".to_vec();
    fs::write(&old_scale, &old_scale_bytes).unwrap();

    let parsed_scale = image_scale(&th.home, "", None, 0.5, "png", 2.0);
    let rec = Recorder::new();
    let report = rec.callback();
    let err = pipeline::run_directory(
        &th.home,
        "fa11a001",
        &in_dir.to_string_lossy(),
        Some(&out_dir.to_string_lossy()),
        &parsed_scale,
        &report,
    )
    .unwrap_err();
    assert!(!err.is_empty(), "scale failure must report an error");
    assert_eq!(
        fs::read(&old_scale).unwrap(),
        old_scale_bytes,
        "scale-mode failure must not touch an existing same-name result"
    );
    assert!(
        part_leftovers(&out_dir).is_empty(),
        "scale failure left temp parts: {:?}",
        part_leftovers(&out_dir)
    );

    // (b) dimension mode, same custom output dir, old result for the exact name.
    let old_dim = out_dir.join("corrupt_64x64.png");
    let old_dim_bytes = b"PRE-EXISTING-DIMENSION-RESULT".to_vec();
    fs::write(&old_dim, &old_dim_bytes).unwrap();
    let parsed_dim = image_dim(&th.home, "", None, 0.5, "png", 64, 64, false);
    let rec_dim = Recorder::new();
    let report_dim = rec_dim.callback();
    let err = pipeline::run_directory(
        &th.home,
        "fa11a002",
        &in_dir.to_string_lossy(),
        Some(&out_dir.to_string_lossy()),
        &parsed_dim,
        &report_dim,
    )
    .unwrap_err();
    assert!(!err.is_empty());
    assert_eq!(
        fs::read(&old_dim).unwrap(),
        old_dim_bytes,
        "dimension-mode failure must not touch an existing same-name result"
    );
    assert!(
        part_leftovers(&out_dir).is_empty(),
        "dimension failure left temp parts: {:?}",
        part_leftovers(&out_dir)
    );
    assert_no_image_intermediates(&th.home);

    // (c) batch into TMP/results/<task>: a failure keeps the deterministic-name
    // result file and leaves no partial/temp files in the results dir.
    let results_dir = th.home.tmp_dir().join("results").join("fa11a003");
    fs::create_dir_all(&results_dir).unwrap();
    let old_batch = results_dir.join("corrupt_x2.jpg");
    let old_batch_bytes = b"PRE-EXISTING-BATCH-RESULT".to_vec();
    fs::write(&old_batch, &old_batch_bytes).unwrap();
    let parsed_jpg = image_scale(&th.home, "", None, 0.5, "jpg", 2.0);
    let rec_batch = Recorder::new();
    let report_batch = rec_batch.callback();
    let files = vec![corrupt.to_string_lossy().into_owned()];
    let err =
        pipeline::run_files(&th.home, "fa11a003", &files, &parsed_jpg, &report_batch).unwrap_err();
    assert!(!err.is_empty());
    assert_eq!(
        fs::read(&old_batch).unwrap(),
        old_batch_bytes,
        "batch failure must keep the old result bytes"
    );
    assert_eq!(
        sorted_names(&results_dir),
        vec!["corrupt_x2.jpg".to_string()],
        "batch failure must leave no extra temp files"
    );
}

#[test]
fn successful_run_replaces_existing_result_bytes_and_cleans_temp() {
    let _serial = serial();
    let th = TestHome::new();
    let fx = Fixtures::new(th.dir.path());

    let in_dir = th.dir.path().join("ok_in");
    let out_dir = th.dir.path().join("ok_out");
    fs::create_dir_all(&in_dir).unwrap();
    fs::create_dir_all(&out_dir).unwrap();
    fs::copy(fx.path("small.png"), in_dir.join("a.png")).unwrap(); // 16x12
    fs::copy(fx.path("small.png"), in_dir.join("b.png")).unwrap();

    // Scale mode: pre-existing bogus result at the exact target name.
    let scale_out = out_dir.join("a_x2.png");
    fs::write(&scale_out, b"BOGUS-OLD-BYTES").unwrap();
    let parsed_scale = image_scale(&th.home, "", None, 0.5, "png", 2.0);
    let rec = Recorder::new();
    let report = rec.callback();
    let results = pipeline::run_directory(
        &th.home,
        "fa11b001",
        &in_dir.to_string_lossy(),
        Some(&out_dir.to_string_lossy()),
        &parsed_scale,
        &report,
    )
    .expect("successful scale directory run");
    assert_eq!(results.len(), 2);
    let bytes = fs::read(&scale_out).unwrap();
    assert!(
        is_png_file(&bytes),
        "scale result must be a real PNG after replacement"
    );
    assert_ne!(
        bytes, b"BOGUS-OLD-BYTES",
        "the old bytes must have been replaced"
    );
    assert_eq!(
        ffmpeg::image_dimensions(&scale_out).unwrap(),
        (32, 24),
        "16x12 at 2x"
    );
    assert!(
        part_leftovers(&out_dir).is_empty(),
        "success left temp parts: {:?}",
        part_leftovers(&out_dir)
    );
    assert_no_image_intermediates(&th.home);

    // Dimension mode: replace a bogus 64x64 target with the fitted 64x48 contain.
    let dim_out = out_dir.join("b_64x64.png");
    fs::write(&dim_out, b"BOGUS-DIM-BYTES").unwrap();
    let parsed_dim = image_dim(&th.home, "", None, 0.5, "png", 64, 64, false);
    let rec_dim = Recorder::new();
    let report_dim = rec_dim.callback();
    let results = pipeline::run_directory(
        &th.home,
        "fa11b002",
        &in_dir.to_string_lossy(),
        Some(&out_dir.to_string_lossy()),
        &parsed_dim,
        &report_dim,
    )
    .expect("successful dimension directory run");
    assert!(results.iter().any(|r| r.filename == "b_64x64.png"));
    let bytes = fs::read(&dim_out).unwrap();
    assert!(is_png_file(&bytes));
    assert_ne!(bytes, b"BOGUS-DIM-BYTES");
    assert_eq!(
        ffmpeg::image_dimensions(&dim_out).unwrap(),
        (64, 48),
        "16x12 contain into 64x64"
    );
    assert!(part_leftovers(&out_dir).is_empty());
    assert_no_image_intermediates(&th.home);
}

#[test]
fn failed_video_run_leaves_no_half_output_and_keeps_previous_result() {
    let _serial = serial();
    let th = TestHome::new();

    let clip = th.dir.path().join("fs_trunc.mp4");
    make_clip(
        &th.home,
        &th.source_video,
        &clip,
        &["-t", "0.5", "-c", "copy", "-movflags", "+faststart"],
    );
    let full = fs::read(&clip).unwrap();
    let cut = truncate_inside_mdat(&full);
    assert!(
        cut.len() < full.len(),
        "the truncated clip must be smaller than the full clip"
    );
    fs::write(&clip, &cut).unwrap();

    let tid = "fa11c001";
    let results_dir = th.home.tmp_dir().join("results").join(tid);
    fs::create_dir_all(&results_dir).unwrap();
    let old = results_dir.join("output.mp4");
    let old_bytes = b"PRE-EXISTING-VIDEO-RESULT-BYTES".to_vec();
    fs::write(&old, &old_bytes).unwrap();

    let parsed = validate(
        &th.home,
        OutputKind::Video,
        "",
        None,
        0.5,
        "mp4",
        Some(2.0),
        None,
        None,
        false,
    );
    let rec = Recorder::new();
    let report = rec.callback();
    let err =
        pipeline::run_video(&th.home, tid, &clip.to_string_lossy(), &parsed, &report).unwrap_err();
    assert!(!err.is_empty(), "a truncated video must fail");
    assert_eq!(
        fs::read(&old).unwrap(),
        old_bytes,
        "a failed video run must not delete or overwrite the previous result"
    );
    assert_eq!(
        sorted_names(&results_dir),
        vec!["output.mp4".to_string()],
        "no half output.<fmt> or temp file may remain after a failed video run"
    );
    assert_no_frame_intermediates(&th.home, tid);
}

#[test]
fn single_pass_video_timeout_removes_partial_output() {
    let _serial = serial();
    let th = TestHome::new();
    let out = th.dir.path().join("timeout_out").join("partial.mp4");
    fs::create_dir_all(out.parent().unwrap()).unwrap();
    // A sentinel proves the failure path actively deletes the target file it was
    // given (this is why the pipeline must hand it a unique temp, not the final
    // result path).
    fs::write(&out, b"SENTINEL").unwrap();

    let model_path = ffmpeg::model_path_relative(&th.home);
    let target = ffmpeg::VideoTarget::Scale(2.0);
    let chain =
        ffmpeg::build_video_filter_chain("realesrgan-x4plus-anime", &model_path, &target, "mp4");
    // The real demo clip takes far longer than this to upscale, so ffmpeg is
    // killed mid-encode (timeout path) after it has opened the output file.
    let err = ffmpeg::single_pass_video(
        &th.home,
        &th.source_video,
        &out,
        &chain,
        "mp4",
        24.0,
        Some(7.55),
        Duration::from_millis(1000),
        |_| {},
    )
    .unwrap_err();
    assert!(err.contains("超时"), "expected a timeout error, got: {err}");
    assert!(
        !out.exists(),
        "single_pass_video must delete the partial output on timeout (L-2)"
    );
    assert!(part_leftovers(out.parent().unwrap()).is_empty());
}
