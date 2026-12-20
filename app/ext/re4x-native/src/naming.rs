//! Result naming and temp/result path rules.
//!
//! Every helper is pure with respect to the filesystem: given the root `TMP`
//! directory (and optionally a task id), it computes the path only — callers
//! create directories with `fs::create_dir_all`. Paths follow the old server:
//!
//! - single image:  `TMP/single/out_<32hex>.<jpg|png>`
//! - batch / dir:   `TMP/results/<task_id>/<result_filename(input, params)>`
//! - video:         `TMP/results/<task_id>/output.<fmt>`
//! - frames:        `TMP/frames/<task_id>`, `TMP/out_frames/<task_id>`, `TMP/frames_4x/<task_id>`
//! - temp files:    `TMP/pipe4x_<32hex>.png`, `TMP/dim_<32hex>.<ext>`,
//!                  `TMP/stg1_<32hex>.png`, `TMP/stg2_<32hex>.png`

use std::path::{Path, PathBuf};

use crate::params::{ParsedParams, video_result_name};

/// 32 lowercase hex characters, the equivalent of `uuid.uuid4().hex`.
pub fn random_hex32() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// Image output extension selection: old `'jpg' if output_format == 'jpg' else 'png'`.
/// Expects the already-normalised format from [`crate::params::validate_params`].
pub fn image_output_extension(output_format: &str) -> &'static str {
    if output_format == "jpg" { "jpg" } else { "png" }
}

/// Python `os.path.splitext(basename)[0]`: strip the final extension, ignoring
/// leading dots unless a non-dot character appears before the last dot.
fn py_stem(file_name: &str) -> &str {
    match file_name.rfind('.') {
        Some(dot) if dot > 0 && file_name[..dot].chars().any(|ch| ch != '.') => &file_name[..dot],
        _ => file_name,
    }
}

/// Result filename for batch/directory tasks (old `_result_filename`).
///
/// Scale mode: `<stem>_x<int(target_scale or 2)>.<ext>` — the scale is truncated
/// toward zero like Python's `int()`; a missing/zero/non-finite scale falls
/// back to 2. Dimension mode: `<stem>_<final_w>x<final_h>.<ext>`. The extension
/// is `jpg` when the normalised output format is `jpg`, otherwise `png`.
pub fn result_filename(input: &Path, params: &ParsedParams) -> String {
    let file_name = match input.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => input.to_string_lossy().into_owned(),
    };
    let base = py_stem(&file_name);
    let ext = image_output_extension(&params.output_format);
    if params.is_dimension() {
        format!(
            "{base}_{}x{}.{ext}",
            params.final_w.unwrap_or(0),
            params.final_h.unwrap_or(0)
        )
    } else {
        // Old: `int(parsed['target_scale'] or 2)`; int() truncates toward zero.
        let scale = match params.target_scale {
            Some(value) if value.is_finite() && value != 0.0 => value,
            _ => 2.0,
        };
        let scale = scale.trunc() as i64;
        format!("{base}_x{scale}.{ext}")
    }
}

/// `TMP/single`: directory holding single-image results.
pub fn single_dir(tmp_dir: &Path) -> PathBuf {
    tmp_dir.join("single")
}

/// `TMP/single/out_<32hex>.<jpg|png>`: a fresh single-image result path.
pub fn single_output_path(tmp_dir: &Path, output_format: &str) -> PathBuf {
    single_dir(tmp_dir).join(format!(
        "out_{}.{}",
        random_hex32(),
        image_output_extension(output_format)
    ))
}

/// `TMP/results/<task_id>`: batch/directory/video results for one task.
pub fn results_dir(tmp_dir: &Path, task_id: &str) -> PathBuf {
    tmp_dir.join("results").join(task_id)
}

/// `TMP/results/<task_id>/<result_filename(input, params)>`: batch/directory output.
pub fn batch_output_path(
    tmp_dir: &Path,
    task_id: &str,
    input: &Path,
    params: &ParsedParams,
) -> PathBuf {
    results_dir(tmp_dir, task_id).join(result_filename(input, params))
}

/// `TMP/results/<task_id>/output.<fmt>`: video result path.
pub fn video_output_path(tmp_dir: &Path, task_id: &str, output_format: &str) -> PathBuf {
    results_dir(tmp_dir, task_id).join(video_result_name(output_format))
}

/// `TMP/pipe4x_<32hex>.png`: 4x model output staged before the ffmpeg resize.
pub fn temp_4x_path(tmp_dir: &Path) -> PathBuf {
    tmp_dir.join(format!("pipe4x_{}.png", random_hex32()))
}

/// Normalise a dimension-stage extension: trim, drop leading dots, lowercase,
/// fall back to `png` when empty.
fn normalize_ext(ext: &str) -> String {
    let cleaned = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    if cleaned.is_empty() {
        "png".to_string()
    } else {
        cleaned
    }
}

/// `TMP/dim_<32hex>.<ext>`: staged result before the crop/contain resize.
/// `ext` may be given with or without a leading dot (`"jpg"` / `".jpg"`);
/// empty falls back to `png`.
pub fn dim_temp_path(tmp_dir: &Path, ext: &str) -> PathBuf {
    tmp_dir.join(format!("dim_{}.{}", random_hex32(), normalize_ext(ext)))
}

/// `TMP/stg1_<32hex>.png`: stage-1 model output of the blend pipeline.
pub fn stage1_temp_path(tmp_dir: &Path) -> PathBuf {
    tmp_dir.join(format!("stg1_{}.png", random_hex32()))
}

/// `TMP/stg2_<32hex>.png`: stage-2 model output of the blend pipeline.
pub fn stage2_temp_path(tmp_dir: &Path) -> PathBuf {
    tmp_dir.join(format!("stg2_{}.png", random_hex32()))
}

/// `TMP/frames/<task_id>`: extracted source frames (legacy video pipeline).
pub fn frames_dir(tmp_dir: &Path, task_id: &str) -> PathBuf {
    tmp_dir.join("frames").join(task_id)
}

/// `TMP/out_frames/<task_id>`: upscaled/resized frames before merging.
pub fn out_frames_dir(tmp_dir: &Path, task_id: &str) -> PathBuf {
    tmp_dir.join("out_frames").join(task_id)
}

/// `TMP/frames_4x/<task_id>`: raw engine-upscaled frames (legacy pipeline).
pub fn frames_4x_dir(tmp_dir: &Path, task_id: &str) -> PathBuf {
    tmp_dir.join("frames_4x").join(task_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::OutputKind;
    use tempfile::tempdir;

    fn parsed(scale: Option<f64>, fw: Option<u32>, fh: Option<u32>, fmt: &str) -> ParsedParams {
        ParsedParams {
            model: "m".into(),
            model2: None,
            mix_ratio: 0.5,
            crop: false,
            target_scale: scale,
            final_w: fw,
            final_h: fh,
            output_format: fmt.into(),
        }
    }

    fn is_hex32(s: &str) -> bool {
        s.len() == 32
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }

    #[test]
    fn random_hex_is_32_lowercase_hex_and_fresh() {
        let a = random_hex32();
        let b = random_hex32();
        assert!(is_hex32(&a), "{a}");
        assert!(is_hex32(&b), "{b}");
        assert_ne!(a, b);
    }

    #[test]
    fn image_output_extension_rules() {
        assert_eq!(image_output_extension("jpg"), "jpg");
        assert_eq!(image_output_extension("png"), "png");
        // Old code: anything that is not exactly "jpg" becomes png.
        assert_eq!(image_output_extension("JPG"), "png");
        assert_eq!(image_output_extension("webp"), "png");
        assert_eq!(image_output_extension(""), "png");
    }

    #[test]
    fn scale_mode_result_filename_truncates_and_defaults_to_2() {
        let input = Path::new("dir/photo.png");
        assert_eq!(
            result_filename(input, &parsed(Some(2.0), None, None, "png")),
            "photo_x2.png"
        );
        // int(2.9) truncates toward zero, it does not round up.
        assert_eq!(
            result_filename(input, &parsed(Some(2.9), None, None, "png")),
            "photo_x2.png"
        );
        assert_eq!(
            result_filename(input, &parsed(Some(3.999), None, None, "jpg")),
            "photo_x3.jpg"
        );
        assert_eq!(
            result_filename(input, &parsed(Some(8.0), None, None, "jpg")),
            "photo_x8.jpg"
        );
        assert_eq!(
            result_filename(input, &parsed(Some(0.1), None, None, "png")),
            "photo_x0.png"
        );
        // "target_scale or 2": None / 0.0 / non-finite -> 2.
        assert_eq!(
            result_filename(input, &parsed(None, None, None, "png")),
            "photo_x2.png"
        );
        assert_eq!(
            result_filename(input, &parsed(Some(0.0), None, None, "png")),
            "photo_x2.png"
        );
        assert_eq!(
            result_filename(input, &parsed(Some(f64::NAN), None, None, "png")),
            "photo_x2.png"
        );
        // Python int() truncates toward zero for negatives too.
        assert_eq!(
            result_filename(input, &parsed(Some(-1.9), None, None, "png")),
            "photo_x-1.png"
        );
        // Not exactly "jpg" -> png extension.
        assert_eq!(
            result_filename(input, &parsed(Some(2.0), None, None, "webp")),
            "photo_x2.png"
        );
    }

    #[test]
    fn dimension_mode_result_filename() {
        let input = Path::new("pics/photo.webp");
        assert_eq!(
            result_filename(input, &parsed(None, Some(800), Some(600), "png")),
            "photo_800x600.png"
        );
        assert_eq!(
            result_filename(input, &parsed(None, Some(1920), Some(1080), "jpg")),
            "photo_1920x1080.jpg"
        );
        // Both dimensions must be positive to be dimension mode; otherwise the
        // scale branch applies (with its default 2).
        assert_eq!(
            result_filename(input, &parsed(None, Some(800), Some(0), "png")),
            "photo_x2.png"
        );
        assert_eq!(
            result_filename(input, &parsed(None, Some(800), None, "png")),
            "photo_x2.png"
        );
    }

    #[test]
    fn stem_handling_matches_python_splitext() {
        let p = parsed(Some(4.0), None, None, "png");
        assert_eq!(result_filename(Path::new("a.b.c.png"), &p), "a.b.c_x4.png");
        assert_eq!(
            result_filename(Path::new("dir/.hidden.png"), &p),
            ".hidden_x4.png"
        );
        // splitext(".png") -> (".png", ""): no extension to strip.
        assert_eq!(result_filename(Path::new(".png"), &p), ".png_x4.png");
        // splitext("a..b") -> ("a.", ".b").
        assert_eq!(result_filename(Path::new("a..b"), &p), "a._x4.png");
        // Uppercase extension is stripped as well.
        assert_eq!(result_filename(Path::new("PHOTO.JPG"), &p), "PHOTO_x4.png");
        assert_eq!(
            result_filename(Path::new("sub/dir/中文 名字.png"), &p),
            "中文 名字_x4.png"
        );
    }

    #[test]
    fn single_output_paths() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("TMP");
        assert_eq!(single_dir(&root), root.join("single"));
        let png = single_output_path(&root, "png");
        assert_eq!(png.parent(), Some(root.join("single").as_path()));
        let name = png.file_name().unwrap().to_str().unwrap();
        let hex = name
            .strip_prefix("out_")
            .and_then(|s| s.strip_suffix(".png"))
            .unwrap();
        assert!(is_hex32(hex), "{name}");
        let jpg = single_output_path(&root, "jpg");
        assert_eq!(jpg.extension().unwrap(), "jpg");
        let other = single_output_path(&root, "jpg");
        assert!(
            other
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("out_")
        );
        assert_ne!(jpg, other);
        // Helpers are pure: nothing was created.
        assert!(!root.exists());
    }

    #[test]
    fn results_and_batch_paths() {
        let root = Path::new("some/TMP");
        assert_eq!(
            results_dir(root, "0123abcd"),
            root.join("results").join("0123abcd")
        );
        let params = parsed(None, Some(640), Some(480), "jpg");
        assert_eq!(
            batch_output_path(root, "deadbeef", Path::new("in/My Pic.png"), &params),
            root.join("results")
                .join("deadbeef")
                .join("My Pic_640x480.jpg")
        );
        let params = parsed(Some(2.5), None, None, "png");
        assert_eq!(
            batch_output_path(root, "deadbeef", Path::new("in/My Pic.png"), &params),
            root.join("results").join("deadbeef").join("My Pic_x2.png")
        );
    }

    #[test]
    fn video_output_paths() {
        let root = Path::new("some/TMP");
        assert_eq!(
            video_output_path(root, "0123abcd", "mp4"),
            root.join("results").join("0123abcd").join("output.mp4")
        );
        assert_eq!(
            video_output_path(root, "0123abcd", "MOV"),
            root.join("results").join("0123abcd").join("output.mov")
        );
        assert_eq!(
            video_output_path(root, "0123abcd", "gif"),
            root.join("results").join("0123abcd").join("output.gif")
        );
    }

    #[test]
    fn temp_paths_follow_the_old_prefixes() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("TMP");

        let p = temp_4x_path(&root);
        assert_eq!(p.parent(), Some(root.as_path()));
        let name = p.file_name().unwrap().to_str().unwrap();
        let hex = name
            .strip_prefix("pipe4x_")
            .and_then(|s| s.strip_suffix(".png"))
            .unwrap();
        assert!(is_hex32(hex), "{name}");
        assert_ne!(temp_4x_path(&root), p);

        let p = dim_temp_path(&root, "jpg");
        let name = p.file_name().unwrap().to_str().unwrap();
        let hex = name
            .strip_prefix("dim_")
            .and_then(|s| s.strip_suffix(".jpg"))
            .unwrap();
        assert!(is_hex32(hex), "{name}");

        let p = dim_temp_path(&root, ".PNG");
        assert_eq!(p.extension().unwrap(), "png");
        let p = dim_temp_path(&root, "");
        assert_eq!(p.extension().unwrap(), "png");
        let p = dim_temp_path(&root, "  .Jpg ");
        assert_eq!(p.extension().unwrap(), "jpg");
        assert_ne!(dim_temp_path(&root, "png"), dim_temp_path(&root, "png"));

        for (path, prefix) in [
            (&stage1_temp_path(&root), "stg1_"),
            (&stage2_temp_path(&root), "stg2_"),
        ] {
            assert_eq!(path.parent(), Some(root.as_path()));
            let name = path.file_name().unwrap().to_str().unwrap();
            let hex = name
                .strip_prefix(prefix)
                .and_then(|s| s.strip_suffix(".png"))
                .unwrap();
            assert!(is_hex32(hex), "{name}");
        }
        assert_ne!(stage1_temp_path(&root), stage2_temp_path(&root));

        // None of the helpers created the root or any file.
        assert!(!root.exists());
    }

    #[test]
    fn frame_directories_per_task() {
        let root = Path::new("TMP");
        assert_eq!(
            frames_dir(root, "a1b2c3d4"),
            root.join("frames").join("a1b2c3d4")
        );
        assert_eq!(
            out_frames_dir(root, "a1b2c3d4"),
            root.join("out_frames").join("a1b2c3d4")
        );
        assert_eq!(
            frames_4x_dir(root, "a1b2c3d4"),
            root.join("frames_4x").join("a1b2c3d4")
        );
    }

    #[test]
    fn parse_validation_output_flows_into_naming() {
        // End-to-end sanity with validate_params: resolved model does not alter
        // naming, normalised format selects jpg.
        let dir = tempdir().unwrap();
        std::fs::File::create(dir.path().join("spanv2.param")).unwrap();
        let raw = crate::api_types::UpscaleParams {
            model: "spanv2".into(),
            second_model: None,
            mix_ratio: 0.5,
            output_format: "JPG".into(),
            scale: Some(3.7),
            width: None,
            height: None,
            crop: false,
        };
        let params = crate::params::validate_params(dir.path(), &raw, OutputKind::Image).unwrap();
        assert_eq!(params.model, "spanv2");
        assert_eq!(
            result_filename(Path::new("x/input.png"), &params),
            "input_x3.jpg"
        );
    }
}
