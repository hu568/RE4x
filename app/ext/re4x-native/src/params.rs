//! Parameter validation and pure geometry helpers.
//!
//! Port of the pure parts of `server/core.py`: `UpscaleService.parse_params`,
//! `_parse_float`, `_is_image_file` / `_is_video_file`, `_even_dimension` and
//! `_compute_dimension_from_size`. No filesystem mutation and no subprocesses
//! happen here; only the models directory is read to validate model names.

use std::collections::BTreeSet;
use std::path::Path;

use crate::api_types::UpscaleParams;
use crate::models::{DEFAULT_MODEL, list_models, resolve_model_param};
use crate::naming;

/// Image input extensions accepted by the pickers, drag-and-drop and backend.
/// Leading dot included; order is the one exposed through `AppInfo`.
pub const IMAGE_EXTENSIONS: &[&str] = &[".jpg", ".jpeg", ".png", ".webp", ".bmp", ".tiff"];

/// Video input extensions accepted everywhere. GIF is an output-only format.
pub const VIDEO_EXTENSIONS: &[&str] = &[".mp4", ".webm", ".avi", ".mov", ".mkv"];

/// Output formats for image tasks, in selector order.
pub const IMAGE_FORMATS: &[&str] = &["png", "jpg"];

/// Output formats for video tasks, in selector order.
pub const VIDEO_FORMATS: &[&str] = &["mp4", "mov", "gif"];

/// Task type discriminator: selects the allowed output formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputKind {
    Image,
    Video,
}

impl OutputKind {
    /// Allowed output formats for this task kind (selector order).
    pub fn formats(self) -> &'static [&'static str] {
        match self {
            OutputKind::Image => IMAGE_FORMATS,
            OutputKind::Video => VIDEO_FORMATS,
        }
    }

    /// Accepted input file extensions for this task kind.
    pub fn input_extensions(self) -> &'static [&'static str] {
        match self {
            OutputKind::Image => IMAGE_EXTENSIONS,
            OutputKind::Video => VIDEO_EXTENSIONS,
        }
    }

    /// True when *path* has an accepted input extension for this task kind.
    pub fn accepts_path(self, path: &Path) -> bool {
        match self {
            OutputKind::Image => is_image_path(path),
            OutputKind::Video => is_video_path(path),
        }
    }
}

/// Validated/normalised parameters (the new typed shape of the old `parsed` dict).
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedParams {
    /// Resolved on-disk model stem, e.g. `realesrgan-x4plus-anime` or
    /// `realesr-animevideov3-x4` (never the collapsed UI base name when it
    /// differs from the file stem).
    pub model: String,
    /// Resolved on-disk stem of the optional second model; `None` when unused.
    pub model2: Option<String>,
    /// Blend opacity, 0 = model 1 only, 1 = model 2 only.
    pub mix_ratio: f64,
    /// Cover-crop to the target box in dimension mode.
    pub crop: bool,
    /// Scale factor in scale mode; `None` in dimension mode.
    pub target_scale: Option<f64>,
    /// Target width in dimension mode; `None` in scale mode.
    pub final_w: Option<u32>,
    /// Target height in dimension mode; `None` in scale mode.
    pub final_h: Option<u32>,
    /// Normalised lowercase output format (`png`/`jpg` or `mp4`/`mov`/`gif`).
    pub output_format: String,
}

impl ParsedParams {
    /// True in dimension mode (both target dimensions present and positive).
    pub fn is_dimension(&self) -> bool {
        matches!((self.final_w, self.final_h), (Some(w), Some(h)) if w > 0 && h > 0)
    }

    /// Result filename for batch/directory tasks, per old `_result_filename`.
    pub fn result_filename(&self, input: &Path) -> String {
        naming::result_filename(input, self)
    }
}

/// Python-ish repr for non-finite floats in error messages (`nan`, `inf`, `-inf`).
fn py_float_repr(value: f64) -> String {
    if value.is_nan() {
        "nan".to_string()
    } else if value == f64::INFINITY {
        "inf".to_string()
    } else if value == f64::NEG_INFINITY {
        "-inf".to_string()
    } else {
        format!("{value}")
    }
}

/// Validate a finite float inside `[min, max]` (the typed equivalent of
/// `_parse_float`; `None`/absent values are handled by the caller).
fn validate_float(
    label: &str,
    value: f64,
    min: (f64, &str),
    max: (f64, &str),
) -> Result<f64, String> {
    if !value.is_finite() {
        return Err(format!(
            "{label}: Value must be a finite number, got: {}",
            py_float_repr(value)
        ));
    }
    if value < min.0 {
        return Err(format!("{label}: Value must be >= {}", min.1));
    }
    if value > max.0 {
        return Err(format!("{label}: Value must be <= {}", max.1));
    }
    Ok(value)
}

/// Validate/normalise UI parameters against the installed models and task type.
///
/// Mirrors `UpscaleService.parse_params` with the typed boundary DTO:
///
/// - `model` empty → [`DEFAULT_MODEL`]; must be an installed base name and is
///   resolved to its real `.param` stem via [`resolve_model_param`].
/// - `second_model` of `None` / `""` / `"None"` → unused; otherwise must be
///   installed and is resolved the same way.
/// - `mix_ratio` must be finite and within `0.0..=1.0` (the DTO carries the 0.5
///   default; a concrete value outside the range is an error, never clamped).
/// - `output_format` empty → first format for *kind*; otherwise lower-cased,
///   trimmed and checked against the kind's allowed formats (never rewritten).
/// - Both `width` and `height` present → dimension mode; both must be positive
///   and `scale` is ignored (as in the old code). Otherwise → scale mode where
///   `scale` defaults to 4.0 and must be finite within `0.1..=8.0`.
pub fn validate_params(
    models_dir: &Path,
    params: &UpscaleParams,
    kind: OutputKind,
) -> Result<ParsedParams, String> {
    // Old: `model = params.get('model') or DEFAULT_MODEL`.
    let requested_model = if params.model.is_empty() {
        DEFAULT_MODEL.to_string()
    } else {
        params.model.clone()
    };

    // Old: `model_2 in (None, '', 'None') -> None`.
    let mut second_model: Option<String> = match params.second_model.as_deref() {
        None | Some("") | Some("None") => None,
        Some(name) => Some(name.to_string()),
    };

    let entries = list_models(models_dir);
    let available: BTreeSet<String> = entries.into_iter().map(|entry| entry.name).collect();
    if !available.contains(&requested_model) {
        let installed = if available.is_empty() {
            "none".to_string()
        } else {
            available.iter().cloned().collect::<Vec<_>>().join(", ")
        };
        return Err(format!(
            "Unknown model: {requested_model} (installed: {installed})"
        ));
    }
    if let Some(name) = second_model.as_deref() {
        if !available.contains(name) {
            return Err(format!("Unknown model: {name}"));
        }
    }

    let model = resolve_model_param(models_dir, &requested_model).ok_or_else(|| {
        format!(
            "Model files (.param/.bin) not found for '{requested_model}' in {}",
            models_dir.display()
        )
    })?;
    if let Some(base) = second_model.clone() {
        let resolved = resolve_model_param(models_dir, &base).ok_or_else(|| {
            format!(
                "Model files (.param/.bin) not found for '{base}' in {}",
                models_dir.display()
            )
        })?;
        second_model = Some(resolved);
    }

    let mix_ratio = validate_float("mix_ratio", params.mix_ratio, (0.0, "0.0"), (1.0, "1.0"))?;

    let crop = params.crop;

    let formats = kind.formats();
    // Old: `str(params.get('output_format') or output_formats[0]).lower().strip()`.
    // Empty string means "absent" → default; whitespace-only is not empty and
    // therefore ends up as an unsupported (empty) format, exactly like before.
    let output_format = if params.output_format.is_empty() {
        formats[0].to_string()
    } else {
        params.output_format.trim().to_lowercase()
    };
    if !formats.contains(&output_format.as_str()) {
        return Err(format!(
            "Unsupported output format: {output_format} (allowed: {})",
            formats.join(", ")
        ));
    }

    let (target_scale, final_w, final_h) =
        if let (Some(width), Some(height)) = (params.width, params.height) {
            if width < 1 || height < 1 {
                return Err("Width and height must be positive".to_string());
            }
            (None, Some(width), Some(height))
        } else {
            // Even a lone provided dimension must be positive; a lone positive
            // value is ignored (scale mode), as the old `has_dim` check did.
            if params.width == Some(0) || params.height == Some(0) {
                return Err("Width and height must be positive".to_string());
            }
            let scale = match params.scale {
                None => 4.0,
                Some(value) => validate_float("scale", value, (0.1, "0.1"), (8.0, "8.0"))?,
            };
            (Some(scale), None, None)
        };

    Ok(ParsedParams {
        model,
        model2: second_model,
        mix_ratio,
        crop,
        target_scale,
        final_w,
        final_h,
        output_format,
    })
}

/// True when *path* has an accepted image input extension (case-insensitive).
/// Mirrors old `_is_image_file`: `os.path.splitext(name.lower())[1] in ALLOWED_EXTENSIONS`.
pub fn is_image_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    let ext = format!(".{}", ext.to_ascii_lowercase());
    IMAGE_EXTENSIONS.contains(&ext.as_str())
}

/// True when *path* has an accepted video input extension (case-insensitive).
pub fn is_video_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    let ext = format!(".{}", ext.to_ascii_lowercase());
    VIDEO_EXTENSIONS.contains(&ext.as_str())
}

/// Round *n* down to the nearest even number, minimum 2.
/// Old `_even_dimension`: `max(2, n & ~1)`.
pub fn even_dimension(n: u32) -> u32 {
    (n & !1).max(2)
}

/// Python's `round(x)` for floats: round to nearest integer with ties going to
/// the even neighbour (banker's rounding). Rust's `f64::round` rounds ties away
/// from zero, which differs at `.5` boundaries. Non-finite values pass through.
pub fn round_half_even(value: f64) -> f64 {
    if !value.is_finite() {
        return value;
    }
    value.round_ties_even()
}

/// Round to the nearest integer (ties to even) and clamp into `u32`.
fn round_to_u32(value: f64) -> u32 {
    let rounded = round_half_even(value);
    if !rounded.is_finite() {
        return if rounded == f64::INFINITY {
            u32::MAX
        } else {
            0
        };
    }
    if rounded <= 0.0 {
        0
    } else if rounded >= u32::MAX as f64 {
        u32::MAX
    } else {
        rounded as u32
    }
}

/// Result of the pure dimension computation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DimensionPlan {
    /// Final output width (always even, minimum 2).
    pub final_w: u32,
    /// Final output height (always even, minimum 2).
    pub final_h: u32,
    /// Effective upscale factor (cover scale for crop, contain scale otherwise).
    pub effective_scale: f64,
    /// Cover intermediate width used by the crop path.
    pub mid_w: u32,
    /// Cover intermediate height used by the crop path.
    pub mid_h: u32,
}

/// Pure-size variant of the dimension computation (old `_compute_dimension_from_size`).
///
/// `crop = true` → cover: fill the target box (effective scale is the larger
/// ratio; the staged image is `mid_w × mid_h` and is then centre-cropped to the
/// even-adjusted target). `crop = false` → contain: fit inside the target box
/// (effective scale is the smaller ratio; both final dimensions are rounded
/// half-to-even and then rounded down to even). `mid_*` are always computed
/// from the cover scale, exactly like the Python helper.
///
/// Source dimensions are clamped to at least 1 defensively so a zero never
/// produces infinities or a panic; real image dimensions are always positive.
pub fn compute_dimension_from_size(
    src_w: u32,
    src_h: u32,
    target_w: u32,
    target_h: u32,
    crop: bool,
) -> DimensionPlan {
    let src_w = src_w.max(1);
    let src_h = src_h.max(1);
    let w_ratio = target_w as f64 / src_w as f64;
    let h_ratio = target_h as f64 / src_h as f64;

    let cover_scale = w_ratio.max(h_ratio);
    let mid_w = round_to_u32(src_w as f64 * cover_scale).max(1);
    let mid_h = round_to_u32(src_h as f64 * cover_scale).max(1);

    if crop {
        DimensionPlan {
            final_w: even_dimension(target_w),
            final_h: even_dimension(target_h),
            effective_scale: cover_scale,
            mid_w,
            mid_h,
        }
    } else {
        let effective_scale = w_ratio.min(h_ratio);
        DimensionPlan {
            final_w: even_dimension(round_to_u32(src_w as f64 * effective_scale)),
            final_h: even_dimension(round_to_u32(src_h as f64 * effective_scale)),
            effective_scale,
            mid_w,
            mid_h,
        }
    }
}

/// Video result name inside the task's results directory: `output.<fmt>`.
pub fn video_result_name(fmt: &str) -> String {
    format!("output.{}", fmt.trim().to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use tempfile::tempdir;

    fn models_dir(files: &[&str]) -> tempfile::TempDir {
        let dir = tempdir().unwrap();
        for name in files {
            File::create(dir.path().join(name)).unwrap();
        }
        dir
    }

    fn fixture_dir() -> tempfile::TempDir {
        models_dir(&[
            "realesrgan-x4plus-anime.param",
            "realesrgan-x4plus.param",
            "realesr-animevideov3-x2.param",
            "realesr-animevideov3-x4.param",
            "spanv2.param",
        ])
    }

    fn base() -> UpscaleParams {
        UpscaleParams {
            model: "realesrgan-x4plus-anime".to_string(),
            second_model: None,
            mix_ratio: 0.5,
            output_format: "png".to_string(),
            scale: None,
            width: None,
            height: None,
            crop: false,
        }
    }

    #[test]
    fn constants_match_the_contract_lists() {
        assert_eq!(
            IMAGE_EXTENSIONS,
            &[".jpg", ".jpeg", ".png", ".webp", ".bmp", ".tiff"]
        );
        assert_eq!(VIDEO_EXTENSIONS, &[".mp4", ".webm", ".avi", ".mov", ".mkv"]);
        assert_eq!(IMAGE_FORMATS, &["png", "jpg"]);
        assert_eq!(VIDEO_FORMATS, &["mp4", "mov", "gif"]);
        assert_eq!(OutputKind::Image.formats(), IMAGE_FORMATS);
        assert_eq!(OutputKind::Video.formats(), VIDEO_FORMATS);
        assert_eq!(OutputKind::Image.input_extensions(), IMAGE_EXTENSIONS);
        assert_eq!(OutputKind::Video.input_extensions(), VIDEO_EXTENSIONS);
    }

    #[test]
    fn defaults_scale_mode() {
        let dir = fixture_dir();
        let parsed = validate_params(dir.path(), &base(), OutputKind::Image).unwrap();
        assert_eq!(parsed.model, "realesrgan-x4plus-anime");
        assert_eq!(parsed.model2, None);
        assert_eq!(parsed.mix_ratio, 0.5);
        assert!(!parsed.crop);
        assert_eq!(parsed.target_scale, Some(4.0));
        assert_eq!(parsed.final_w, None);
        assert_eq!(parsed.final_h, None);
        assert_eq!(parsed.output_format, "png");
        assert!(!parsed.is_dimension());
    }

    #[test]
    fn empty_model_falls_back_to_default_model() {
        let dir = fixture_dir();
        let mut p = base();
        p.model = String::new();
        let parsed = validate_params(dir.path(), &p, OutputKind::Image).unwrap();
        assert_eq!(parsed.model, DEFAULT_MODEL);
    }

    #[test]
    fn empty_model_falls_back_to_missing_default_and_reports_installed() {
        let dir = models_dir(&["spanv2.param"]);
        let mut p = base();
        p.model = String::new();
        let err = validate_params(dir.path(), &p, OutputKind::Image).unwrap_err();
        assert_eq!(
            err,
            "Unknown model: realesrgan-x4plus-anime (installed: spanv2)"
        );
    }

    #[test]
    fn unknown_model_lists_installed_names_sorted_or_none() {
        let dir = fixture_dir();
        let mut p = base();
        p.model = "nope".into();
        let err = validate_params(dir.path(), &p, OutputKind::Image).unwrap_err();
        assert_eq!(
            err,
            "Unknown model: nope (installed: realesr-animevideov3, realesrgan-x4plus, realesrgan-x4plus-anime, spanv2)"
        );

        let empty = tempdir().unwrap();
        let err = validate_params(empty.path(), &p, OutputKind::Image).unwrap_err();
        assert_eq!(err, "Unknown model: nope (installed: none)");

        let missing = empty.path().join("not-there");
        let err = validate_params(&missing, &p, OutputKind::Image).unwrap_err();
        assert_eq!(err, "Unknown model: nope (installed: none)");
    }

    #[test]
    fn model_base_name_is_resolved_to_on_disk_stem() {
        let dir = fixture_dir();
        let mut p = base();
        p.model = "realesr-animevideov3".into();
        let parsed = validate_params(dir.path(), &p, OutputKind::Image).unwrap();
        assert_eq!(parsed.model, "realesr-animevideov3-x4");

        p.model = "spanv2".into();
        let parsed = validate_params(dir.path(), &p, OutputKind::Image).unwrap();
        assert_eq!(parsed.model, "spanv2");
    }

    #[test]
    fn second_model_absent_empty_or_none_string_means_unused() {
        let dir = fixture_dir();
        for second in [None, Some(""), Some("None")] {
            let mut p = base();
            p.second_model = second.map(|s| s.to_string());
            let parsed = validate_params(dir.path(), &p, OutputKind::Image).unwrap();
            assert_eq!(parsed.model2, None);
        }
        let mut p = base();
        p.second_model = Some(" ".into());
        let err = validate_params(dir.path(), &p, OutputKind::Image).unwrap_err();
        assert_eq!(err, "Unknown model:  ");
    }

    #[test]
    fn second_model_is_validated_and_resolved() {
        let dir = fixture_dir();
        let mut p = base();
        p.second_model = Some("realesr-animevideov3".into());
        let parsed = validate_params(dir.path(), &p, OutputKind::Image).unwrap();
        assert_eq!(parsed.model2.as_deref(), Some("realesr-animevideov3-x4"));

        let mut p = base();
        p.second_model = Some("bogus".into());
        let err = validate_params(dir.path(), &p, OutputKind::Image).unwrap_err();
        assert_eq!(err, "Unknown model: bogus");
    }

    #[test]
    fn scale_defaults_and_boundaries() {
        let dir = fixture_dir();
        let mut p = base();
        p.scale = None;
        assert_eq!(
            validate_params(dir.path(), &p, OutputKind::Image)
                .unwrap()
                .target_scale,
            Some(4.0)
        );

        for ok in [0.1, 1.0, 2.5, 4.0, 8.0] {
            p.scale = Some(ok);
            let parsed = validate_params(dir.path(), &p, OutputKind::Image).unwrap();
            assert_eq!(parsed.target_scale, Some(ok));
            assert!(!parsed.is_dimension());
        }
        p.scale = Some(0.09);
        let err = validate_params(dir.path(), &p, OutputKind::Image).unwrap_err();
        assert_eq!(err, "scale: Value must be >= 0.1");
        p.scale = Some(8.01);
        let err = validate_params(dir.path(), &p, OutputKind::Image).unwrap_err();
        assert_eq!(err, "scale: Value must be <= 8.0");
        p.scale = Some(0.0);
        assert_eq!(
            validate_params(dir.path(), &p, OutputKind::Image).unwrap_err(),
            "scale: Value must be >= 0.1"
        );
        p.scale = Some(-2.0);
        assert_eq!(
            validate_params(dir.path(), &p, OutputKind::Image).unwrap_err(),
            "scale: Value must be >= 0.1"
        );
    }

    #[test]
    fn non_finite_scale_and_mix_ratio_are_rejected() {
        let dir = fixture_dir();
        let mut p = base();
        for (v, repr) in [
            (f64::NAN, "nan"),
            (f64::INFINITY, "inf"),
            (f64::NEG_INFINITY, "-inf"),
        ] {
            p.scale = Some(v);
            let err = validate_params(dir.path(), &p, OutputKind::Image).unwrap_err();
            assert_eq!(
                err,
                format!("scale: Value must be a finite number, got: {repr}")
            );
            p.scale = None;
            p.mix_ratio = v;
            let err = validate_params(dir.path(), &p, OutputKind::Image).unwrap_err();
            assert_eq!(
                err,
                format!("mix_ratio: Value must be a finite number, got: {repr}")
            );
            p.mix_ratio = 0.5;
        }
    }

    #[test]
    fn mix_ratio_boundaries() {
        let dir = fixture_dir();
        let mut p = base();
        for ok in [0.0, 0.25, 0.5, 1.0] {
            p.mix_ratio = ok;
            assert_eq!(
                validate_params(dir.path(), &p, OutputKind::Image)
                    .unwrap()
                    .mix_ratio,
                ok
            );
        }
        p.mix_ratio = -0.01;
        assert_eq!(
            validate_params(dir.path(), &p, OutputKind::Image).unwrap_err(),
            "mix_ratio: Value must be >= 0.0"
        );
        p.mix_ratio = 1.01;
        assert_eq!(
            validate_params(dir.path(), &p, OutputKind::Image).unwrap_err(),
            "mix_ratio: Value must be <= 1.0"
        );
    }

    #[test]
    fn dimension_mode_sets_final_size_and_ignores_scale() {
        let dir = fixture_dir();
        let mut p = base();
        p.width = Some(800);
        p.height = Some(600);
        p.crop = true;
        p.scale = Some(999.0); // ignored in dimension mode, like the old code
        let parsed = validate_params(dir.path(), &p, OutputKind::Image).unwrap();
        assert_eq!(parsed.final_w, Some(800));
        assert_eq!(parsed.final_h, Some(600));
        assert_eq!(parsed.target_scale, None);
        assert!(parsed.crop);
        assert!(parsed.is_dimension());
    }

    #[test]
    fn zero_dimensions_are_rejected() {
        let dir = fixture_dir();
        let mut p = base();
        p.width = Some(0);
        p.height = Some(100);
        assert_eq!(
            validate_params(dir.path(), &p, OutputKind::Image).unwrap_err(),
            "Width and height must be positive"
        );
        p.width = Some(100);
        p.height = Some(0);
        assert_eq!(
            validate_params(dir.path(), &p, OutputKind::Image).unwrap_err(),
            "Width and height must be positive"
        );
        // A lone zero dimension is rejected as well.
        p.width = Some(0);
        p.height = None;
        assert_eq!(
            validate_params(dir.path(), &p, OutputKind::Image).unwrap_err(),
            "Width and height must be positive"
        );
    }

    #[test]
    fn lone_positive_dimension_falls_back_to_scale_mode() {
        let dir = fixture_dir();
        let mut p = base();
        p.width = Some(800);
        p.height = None;
        p.scale = Some(2.0);
        let parsed = validate_params(dir.path(), &p, OutputKind::Image).unwrap();
        assert_eq!(parsed.final_w, None);
        assert_eq!(parsed.final_h, None);
        assert_eq!(parsed.target_scale, Some(2.0));
        assert!(!parsed.is_dimension());

        p.width = None;
        p.height = Some(600);
        p.scale = None;
        let parsed = validate_params(dir.path(), &p, OutputKind::Image).unwrap();
        assert_eq!(parsed.target_scale, Some(4.0));
        assert_eq!(parsed.final_w, None);
        assert_eq!(parsed.final_h, None);
    }

    #[test]
    fn image_formats_default_case_trim_and_strictness() {
        let dir = fixture_dir();
        let mut p = base();
        p.output_format = String::new();
        assert_eq!(
            validate_params(dir.path(), &p, OutputKind::Image)
                .unwrap()
                .output_format,
            "png"
        );
        p.output_format = "PNG".into();
        assert_eq!(
            validate_params(dir.path(), &p, OutputKind::Image)
                .unwrap()
                .output_format,
            "png"
        );
        p.output_format = "  JpG ".into();
        assert_eq!(
            validate_params(dir.path(), &p, OutputKind::Image)
                .unwrap()
                .output_format,
            "jpg"
        );
        p.output_format = "webp".into();
        assert_eq!(
            validate_params(dir.path(), &p, OutputKind::Image).unwrap_err(),
            "Unsupported output format: webp (allowed: png, jpg)"
        );
        p.output_format = "mp4".into();
        assert_eq!(
            validate_params(dir.path(), &p, OutputKind::Image).unwrap_err(),
            "Unsupported output format: mp4 (allowed: png, jpg)"
        );
        p.output_format = "   ".into();
        assert_eq!(
            validate_params(dir.path(), &p, OutputKind::Image).unwrap_err(),
            "Unsupported output format:  (allowed: png, jpg)"
        );
    }

    #[test]
    fn video_formats_default_case_and_strictness() {
        let dir = fixture_dir();
        let mut p = base();
        p.output_format = String::new();
        assert_eq!(
            validate_params(dir.path(), &p, OutputKind::Video)
                .unwrap()
                .output_format,
            "mp4"
        );
        for f in ["mp4", "MOV", " gif "] {
            p.output_format = f.into();
            let expected = f.trim().to_lowercase();
            assert_eq!(
                validate_params(dir.path(), &p, OutputKind::Video)
                    .unwrap()
                    .output_format,
                expected
            );
        }
        p.output_format = "png".into();
        assert_eq!(
            validate_params(dir.path(), &p, OutputKind::Video).unwrap_err(),
            "Unsupported output format: png (allowed: mp4, mov, gif)"
        );
        p.output_format = "webm".into();
        assert_eq!(
            validate_params(dir.path(), &p, OutputKind::Video).unwrap_err(),
            "Unsupported output format: webm (allowed: mp4, mov, gif)"
        );
    }

    #[test]
    fn is_image_and_video_paths_case_insensitive_and_strict() {
        for name in [
            "a.jpg",
            "a.JPEG",
            "a.png",
            "a.WEBP",
            "a.bmp",
            "a.tiff",
            "dir.v1/a.PNG",
            "archive.tar.png",
        ] {
            assert!(is_image_path(Path::new(name)), "{name}");
            assert!(!is_video_path(Path::new(name)), "{name}");
        }
        for name in [
            "a.gif",
            "a.tif",
            "a.jpe",
            "a",
            "a.png.bak",
            ".png",
            "a.param",
        ] {
            assert!(!is_image_path(Path::new(name)), "{name}");
        }
        for name in ["a.mp4", "a.WEBM", "a.avi", "a.MOV", "a.mkv", "dir/a.Mp4"] {
            assert!(is_video_path(Path::new(name)), "{name}");
            assert!(!is_image_path(Path::new(name)), "{name}");
        }
        for name in ["a.gif", "a.mp4.tmp", "a", ".mp4", "a.png", "a.mpg"] {
            assert!(!is_video_path(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn output_kind_accepts_path() {
        assert!(OutputKind::Image.accepts_path(Path::new("x.png")));
        assert!(!OutputKind::Image.accepts_path(Path::new("x.gif")));
        assert!(OutputKind::Video.accepts_path(Path::new("x.mkv")));
        assert!(!OutputKind::Video.accepts_path(Path::new("x.gif")));
    }

    #[test]
    fn even_dimension_rules() {
        assert_eq!(even_dimension(0), 2);
        assert_eq!(even_dimension(1), 2);
        assert_eq!(even_dimension(2), 2);
        assert_eq!(even_dimension(3), 2);
        assert_eq!(even_dimension(4), 4);
        assert_eq!(even_dimension(5), 4);
        assert_eq!(even_dimension(7), 6);
        assert_eq!(even_dimension(8), 8);
        assert_eq!(even_dimension(1921), 1920);
        assert_eq!(even_dimension(2_000_000_001), 2_000_000_000);
        assert_eq!(even_dimension(u32::MAX), u32::MAX - 1);
    }

    #[test]
    fn round_half_even_matches_python_bankers_rounding() {
        assert_eq!(round_half_even(0.5), 0.0);
        assert_eq!(round_half_even(1.5), 2.0);
        assert_eq!(round_half_even(2.5), 2.0);
        assert_eq!(round_half_even(3.5), 4.0);
        assert_eq!(round_half_even(4.5), 4.0);
        assert_eq!(round_half_even(5.5), 6.0);
        assert_eq!(round_half_even(-0.5), 0.0);
        assert_eq!(round_half_even(-1.5), -2.0);
        assert_eq!(round_half_even(-2.5), -2.0);
        assert_eq!(round_half_even(-3.5), -4.0);
        // Values that are not exact halves go to the nearest integer.
        assert_eq!(round_half_even(0.49999999999999994), 0.0);
        assert_eq!(round_half_even(0.5000000000000001), 1.0);
        assert_eq!(round_half_even(2.675), 3.0); // binary value is slightly above 2.675
        assert_eq!(round_half_even(1.2345), 1.0);
        assert_eq!(round_half_even(-1.2345), -1.0);
        assert_eq!(round_half_even(1234.0), 1234.0);
        assert!(round_half_even(f64::NAN).is_nan());
        assert_eq!(round_half_even(f64::INFINITY), f64::INFINITY);
        // Contrast with Rust's default round (ties away) to prove the difference.
        assert_eq!((2.5_f64).round(), 3.0);
        assert_eq!(round_half_even(2.5), 2.0);
    }

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn dimension_contain_example() {
        let plan = compute_dimension_from_size(1920, 1080, 800, 600, false);
        assert_eq!(plan.final_w, 800);
        assert_eq!(plan.final_h, 450);
        assert!(approx(plan.effective_scale, 800.0 / 1920.0));
        assert_eq!(plan.mid_w, 1067);
        assert_eq!(plan.mid_h, 600);

        let plan = compute_dimension_from_size(800, 600, 400, 400, false);
        assert_eq!(plan.final_w, 400);
        assert_eq!(plan.final_h, 300);
        assert_eq!(plan.effective_scale, 0.5);
        assert_eq!(plan.mid_w, 533);
        assert_eq!(plan.mid_h, 400);
    }

    #[test]
    fn dimension_crop_example_and_odd_targets() {
        let plan = compute_dimension_from_size(1920, 1080, 800, 600, true);
        assert_eq!(plan.final_w, 800);
        assert_eq!(plan.final_h, 600);
        assert!(approx(plan.effective_scale, 600.0 / 1080.0));
        assert_eq!(plan.mid_w, 1067);
        assert_eq!(plan.mid_h, 600);

        // Odd targets are still even-adjusted for the final output; the cover
        // intermediate is computed from the raw target box.
        let plan = compute_dimension_from_size(1920, 1080, 801, 601, true);
        assert_eq!(plan.final_w, 800);
        assert_eq!(plan.final_h, 600);
        assert_eq!(plan.mid_w, 1068);
        assert_eq!(plan.mid_h, 601);
        assert!(approx(plan.effective_scale, 601.0 / 1080.0));
    }

    #[test]
    fn dimension_mid_uses_bankers_rounding() {
        // cover = max(5/2, 1/1) = 2.5; mid_h = round(1 * 2.5) = 2 (ties to even),
        // not 3 as Rust's f64::round would produce.
        let down = compute_dimension_from_size(2, 1, 5, 1, true);
        assert_eq!(down.effective_scale, 2.5);
        assert_eq!(down.mid_w, 5);
        assert_eq!(down.mid_h, 2);
        assert_eq!(down.final_w, 4);
        assert_eq!(down.final_h, 2);

        // mid_h = round(3 * 2.5) = round(7.5) = 8 (ties to even, rounding up).
        let up = compute_dimension_from_size(2, 3, 5, 3, true);
        assert_eq!(up.effective_scale, 2.5);
        assert_eq!(up.mid_w, 5);
        assert_eq!(up.mid_h, 8);
        assert_eq!(up.final_w, 4);
        assert_eq!(up.final_h, 2);
    }

    #[test]
    fn dimension_contain_smaller_than_source_and_tiny_values() {
        let plan = compute_dimension_from_size(100, 100, 1, 1, false);
        assert_eq!(plan.final_w, 2);
        assert_eq!(plan.final_h, 2);
        assert_eq!(plan.effective_scale, 0.01);
        assert_eq!(plan.mid_w, 1);
        assert_eq!(plan.mid_h, 1);

        let plan = compute_dimension_from_size(3, 3, 1, 1, false);
        assert_eq!(plan.final_w, 2);
        assert_eq!(plan.final_h, 2);
    }

    #[test]
    fn dimension_extreme_and_zero_source_do_not_panic() {
        let plan = compute_dimension_from_size(1, 1, u32::MAX, u32::MAX, false);
        assert_eq!(plan.final_w, u32::MAX - 1);
        assert_eq!(plan.final_h, u32::MAX - 1);
        assert_eq!(plan.mid_w, u32::MAX);
        assert_eq!(plan.mid_h, u32::MAX);

        // Overflowing intermediate saturates instead of panicking.
        let plan = compute_dimension_from_size(1, 4_000_000_000, u32::MAX, u32::MAX, true);
        assert_eq!(plan.final_w, u32::MAX - 1);
        assert_eq!(plan.final_h, u32::MAX - 1);
        assert_eq!(plan.mid_w, u32::MAX);
        assert_eq!(plan.mid_h, u32::MAX);

        // Zero source dimensions are clamped to 1 defensively.
        let plan = compute_dimension_from_size(0, 100, 10, 10, false);
        assert_eq!(plan.final_w, 2);
        assert_eq!(plan.final_h, 10);
        assert!(plan.effective_scale.is_finite());
    }

    #[test]
    fn is_dimension_helper_requires_both_positive() {
        let p = ParsedParams {
            model: "m".into(),
            model2: None,
            mix_ratio: 0.5,
            crop: false,
            target_scale: None,
            final_w: Some(800),
            final_h: Some(600),
            output_format: "png".into(),
        };
        assert!(p.is_dimension());
        let mut missing_h = p.clone();
        missing_h.final_h = None;
        assert!(!missing_h.is_dimension());
        let mut zero = p.clone();
        zero.final_h = Some(0);
        assert!(!zero.is_dimension());
        let scale_mode = ParsedParams {
            target_scale: Some(4.0),
            final_w: None,
            final_h: None,
            ..p
        };
        assert!(!scale_mode.is_dimension());
    }

    #[test]
    fn parsed_params_result_filename_delegates_to_naming_rules() {
        let input = Path::new("pics/My.Photo.JPG");
        let scale = ParsedParams {
            model: "m".into(),
            model2: None,
            mix_ratio: 0.5,
            crop: false,
            target_scale: Some(2.5),
            final_w: None,
            final_h: None,
            output_format: "png".into(),
        };
        assert_eq!(scale.result_filename(input), "My.Photo_x2.png");
        let dim = ParsedParams {
            target_scale: None,
            final_w: Some(800),
            final_h: Some(600),
            output_format: "jpg".into(),
            ..scale.clone()
        };
        assert_eq!(dim.result_filename(input), "My.Photo_800x600.jpg");
    }

    #[test]
    fn video_result_name_formats() {
        assert_eq!(video_result_name("mp4"), "output.mp4");
        assert_eq!(video_result_name("MOV"), "output.mov");
        assert_eq!(video_result_name(" gif "), "output.gif");
        assert_eq!(video_result_name(""), "output.");
    }
}
