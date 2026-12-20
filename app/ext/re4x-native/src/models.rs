//! Model auto-detection for RE4x SD Enhance.
//!
//! Port of the pure logic in `server/models.py`: scan a models directory for
//! `.param` files, collapse scale variants (`name-x2`, `name-x3`, `name-x4`)
//! into one base entry carrying the maximum scale, and resolve a base name back
//! to the real on-disk file stem used by the engine / ffmpeg `realesrgan` filter.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Model pre-selected on startup (base name, as returned by [`list_models`]).
/// The single source of truth shared by parameter validation and the GUI.
pub const DEFAULT_MODEL: &str = "realesrgan-x4plus-anime";

/// One installed model discovered from `*.param` files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelEntry {
    /// Base name used by the UI and accepted in params.
    pub name: String,
    /// Human-readable label (known mapping, else title-cased name).
    pub display_name: String,
    /// Maximum detected scale factor (defaults to 4).
    pub max_scale: u32,
    /// Short description (known mapping, else `<name> (<max_scale>x)`).
    pub description: String,
}

/// Known display names, mirroring `DISPLAY_NAMES` in `server/models.py`.
fn known_display_name(name: &str) -> Option<&'static str> {
    match name {
        "realesr-animevideov3" => Some("RealESRGAN AnimeVideo v3"),
        "realesrgan-x4plus" => Some("R-ESRGAN 4x+"),
        "realesrgan-x4plus-anime" => Some("R-ESRGAN 4x+ Anime"),
        "spanv2" => Some("SPANV2 (NTIRE2026)"),
        _ => None,
    }
}

/// Known descriptions, mirroring `DESCRIPTIONS` in `server/models.py`.
fn known_description(name: &str) -> Option<&'static str> {
    match name {
        "realesr-animevideov3" => Some("Anime video, 2x/3x/4x"),
        "realesrgan-x4plus" => Some("General image (4x)"),
        "realesrgan-x4plus-anime" => Some("Anime image (recommended, 4x)"),
        "spanv2" => Some("NTIRE2026 Efficient SR (4x)"),
        _ => None,
    }
}

/// Python `str.title()` for the strings we deal with: a character is upper-cased
/// when the preceding character was not cased, otherwise lower-cased; every
/// non-cased character (digits, spaces, punctuation) starts a new word.
fn py_title(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_cased = false;
    for ch in s.chars() {
        let cased = ch.is_uppercase() || ch.is_lowercase();
        if cased {
            if prev_cased {
                out.extend(ch.to_lowercase());
            } else {
                out.extend(ch.to_uppercase());
            }
        } else {
            out.push(ch);
        }
        prev_cased = cased;
    }
    out
}

/// Human-readable display name, falling back to `name.replace("-", " ").title()`.
fn infer_display_name(name: &str) -> String {
    match known_display_name(name) {
        Some(display) => display.to_string(),
        None => py_title(&name.replace('-', " ")),
    }
}

/// Short description, falling back to `<name> (<max_scale>x)`.
fn infer_description(name: &str, max_scale: u32) -> String {
    match known_description(name) {
        Some(description) => description.to_string(),
        None => format!("{name} ({max_scale}x)"),
    }
}

/// Match Python's `^(.*?)-x(\d+)$` against a `.param` stem.
///
/// The lazy prefix and the anchored digit suffix mean the *last* `-x` whose
/// remainder is entirely digits wins. Returns `(base_name, scale)`; an
/// overflowing scale saturates to `u32::MAX` (Python ints are unbounded, the
/// DTO's `max_scale` is not).
fn split_scale_suffix(stem: &str) -> Option<(&str, u32)> {
    let idx = stem.rfind("-x")?;
    let digits = &stem[idx + 2..];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let scale = digits.parse::<u32>().unwrap_or(u32::MAX);
    Some((&stem[..idx], scale))
}

/// List `.param` entries (file names only; UTF-8 names) in Python's
/// `sorted(os.listdir(...))` order. Unreadable directories yield an empty list.
fn param_file_names(models_dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(models_dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.ends_with(".param"))
        .collect();
    names.sort();
    names
}

/// Scan *models_dir* for `.param` files and return a deduplicated, sorted list
/// of model descriptors. Never fails: a missing/unreadable directory yields an
/// empty list.
pub fn list_models(models_dir: &Path) -> Vec<ModelEntry> {
    if !models_dir.is_dir() {
        return Vec::new();
    }

    // BTreeMap iterates in Python's `sorted(gathered)` order.
    let mut gathered: BTreeMap<String, Option<u32>> = BTreeMap::new();
    for entry in param_file_names(models_dir) {
        // `.param` is 6 ASCII bytes, so stripping it is always on a char boundary.
        let stem = &entry[..entry.len() - ".param".len()];
        let (base, scale) = match split_scale_suffix(stem) {
            Some((base, scale)) => (base, Some(scale)),
            None => (stem, None),
        };
        match gathered.get_mut(base) {
            None => {
                gathered.insert(base.to_string(), scale);
            }
            Some(existing) => {
                if let Some(scale) = scale {
                    match *existing {
                        Some(prev) if prev >= scale => {}
                        _ => *existing = Some(scale),
                    }
                }
            }
        }
    }

    gathered
        .into_iter()
        .map(|(name, max_scale)| {
            let max_scale = max_scale.unwrap_or(4);
            ModelEntry {
                display_name: infer_display_name(&name),
                description: infer_description(&name, max_scale),
                name,
                max_scale,
            }
        })
        .collect()
}

/// Map a GUI model base name to the on-disk `.param` file stem.
///
/// Preference (as in `server/models.py`): exact `<name>.param` → `<name>-x4.param`
/// → highest `<name>-x<N>.param`. Returns `None` when no file matches.
pub fn resolve_model_param(models_dir: &Path, name: &str) -> Option<String> {
    if !models_dir.is_dir() {
        return None;
    }
    if models_dir.join(format!("{name}.param")).is_file() {
        return Some(name.to_string());
    }

    let prefix = format!("{name}-x");
    let mut entries = param_file_names(models_dir);
    entries.sort();
    let mut best: Option<(u64, String)> = None;
    for entry in entries {
        let Some(rest) = entry.strip_prefix(&prefix) else {
            continue;
        };
        let Some(digits) = rest.strip_suffix(".param") else {
            continue;
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let n = digits.parse::<u64>().unwrap_or(u64::MAX);
        if n == 4 {
            // Old implementation returns the constructed `name-x4` stem here
            // (even for zero-padded names such as `name-x04.param`).
            return Some(format!("{name}-x4"));
        }
        match &best {
            Some((best_n, _)) if *best_n >= n => {}
            _ => {
                // `.param` is 6 ASCII bytes.
                best = Some((n, entry[..entry.len() - ".param".len()].to_string()));
            }
        }
    }
    best.map(|(_, stem)| stem)
}

/// Pick the model the UI should pre-select: [`DEFAULT_MODEL`] when present,
/// otherwise the first detected model, otherwise `None`.
pub fn default_model_name(models: &[ModelEntry]) -> Option<String> {
    if models.iter().any(|m| m.name == DEFAULT_MODEL) {
        return Some(DEFAULT_MODEL.to_string());
    }
    models.first().map(|m| m.name.clone())
}

// Conversions to the boundary DTO (lead-owned api_types.rs) for convenience.
impl From<ModelEntry> for crate::api_types::ModelInfo {
    fn from(entry: ModelEntry) -> Self {
        Self {
            name: entry.name,
            display_name: entry.display_name,
            max_scale: entry.max_scale,
            description: entry.description,
        }
    }
}

impl From<&ModelEntry> for crate::api_types::ModelInfo {
    fn from(entry: &ModelEntry) -> Self {
        Self {
            name: entry.name.clone(),
            display_name: entry.display_name.clone(),
            max_scale: entry.max_scale,
            description: entry.description.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use tempfile::tempdir;

    fn touch(dir: &Path, name: &str) {
        File::create(dir.join(name)).unwrap();
    }

    fn make_dir(files: &[&str]) -> tempfile::TempDir {
        let dir = tempdir().unwrap();
        for name in files {
            touch(dir.path(), name);
        }
        dir
    }

    #[test]
    fn py_title_matches_python_examples() {
        assert_eq!(
            py_title("realesrgan x4plus anime"),
            "Realesrgan X4Plus Anime"
        );
        // str.title() keeps punctuation and upper-cases the letter after it.
        assert_eq!(py_title("model2-v2"), "Model2-V2");
        assert_eq!(py_title("under_score"), "Under_Score");
        assert_eq!(py_title("VERY-UPPER"), "Very-Upper");
        assert_eq!(py_title("mixed-CASE-name"), "Mixed-Case-Name");
        // The display-name fallback replaces dashes with spaces before title().
        assert_eq!(
            py_title(&"my-cool-model".replace('-', " ")),
            "My Cool Model"
        );
        assert_eq!(py_title(""), "");
    }

    #[test]
    fn missing_directory_is_empty_and_never_panics() {
        let dir = tempdir().unwrap();
        let missing = dir.path().join("does-not-exist");
        assert!(list_models(&missing).is_empty());
        assert_eq!(
            resolve_model_param(&missing, "realesrgan-x4plus-anime"),
            None
        );
        assert_eq!(default_model_name(&[]), None);
    }

    #[test]
    fn list_models_known_metadata_dedup_max_scale_and_sorting() {
        let dir = make_dir(&[
            "spanv2.param",
            "realesrgan-x4plus-anime.param",
            "realesr-animevideov3-x3.param",
            "ignored.bin",
            "realesrgan-x4plus.param",
            "realesr-animevideov3-x2.param",
            "realesr-animevideov3-x4.param",
            "README.md",
            "ignore.param.bak",
            "my-cool-model-x6.param",
            "plain.param",
            "my-cool-model-x2.param",
            "UPPER.PARAM",
        ]);
        let models = list_models(dir.path());
        let expected = vec![
            ModelEntry {
                name: "my-cool-model".into(),
                display_name: "My Cool Model".into(),
                max_scale: 6,
                description: "my-cool-model (6x)".into(),
            },
            ModelEntry {
                name: "plain".into(),
                display_name: "Plain".into(),
                max_scale: 4,
                description: "plain (4x)".into(),
            },
            ModelEntry {
                name: "realesr-animevideov3".into(),
                display_name: "RealESRGAN AnimeVideo v3".into(),
                max_scale: 4,
                description: "Anime video, 2x/3x/4x".into(),
            },
            ModelEntry {
                name: "realesrgan-x4plus".into(),
                display_name: "R-ESRGAN 4x+".into(),
                max_scale: 4,
                description: "General image (4x)".into(),
            },
            ModelEntry {
                name: "realesrgan-x4plus-anime".into(),
                display_name: "R-ESRGAN 4x+ Anime".into(),
                max_scale: 4,
                description: "Anime image (recommended, 4x)".into(),
            },
            ModelEntry {
                name: "spanv2".into(),
                display_name: "SPANV2 (NTIRE2026)".into(),
                max_scale: 4,
                description: "NTIRE2026 Efficient SR (4x)".into(),
            },
        ];
        assert_eq!(models, expected);
    }

    #[test]
    fn list_models_suffix_edge_cases() {
        let dir = make_dir(&[
            "weird-xabc.param",
            "odd-x0.param",
            "odd-x04.param",
            "multi-x4-extra.param",
            "under_score-x2.param",
            "upper-x10.param",
            "upper-x9.param",
            "upper-x2.param",
            "solo-x8.param",
            "trail-x.param",
        ]);
        let models = list_models(dir.path());
        let find = |name: &str| models.iter().find(|m| m.name == name).cloned();

        // Not a scale suffix: kept whole, default scale 4.
        assert_eq!(find("weird-xabc").unwrap().max_scale, 4);
        assert_eq!(find("multi-x4-extra").unwrap().max_scale, 4);
        // Trailing "-x" without digits is not a match either.
        assert_eq!(find("trail-x").unwrap().max_scale, 4);
        // Scale 0 is a real suffix value (not replaced by the default 4)...
        // ...and the later x04 variant wins as max scale 4.
        assert_eq!(find("odd").unwrap().max_scale, 4);
        // Numeric, not lexical, comparison: 10 > 9 > 2.
        let upper = find("upper").unwrap();
        assert_eq!(upper.max_scale, 10);
        assert_eq!(upper.description, "upper (10x)");
        assert_eq!(upper.display_name, "Upper");
        // A suffix with no other variant is still that variant's scale.
        assert_eq!(find("solo").unwrap().max_scale, 8);
        assert_eq!(find("under_score").unwrap().display_name, "Under_Score");
        // Deduplicated to one entry per base name.
        assert_eq!(models.iter().filter(|m| m.name == "upper").count(), 1);
    }

    #[test]
    fn list_models_zero_scale_without_other_variant_stays_zero() {
        let dir = make_dir(&["odd-x0.param"]);
        let models = list_models(dir.path());
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].name, "odd");
        assert_eq!(models[0].max_scale, 0);
        assert_eq!(models[0].description, "odd (0x)");
    }

    #[test]
    fn default_model_prefers_installed_default_else_first_else_none() {
        let dir = make_dir(&[
            "spanv2.param",
            "realesrgan-x4plus-anime.param",
            "realesrgan-x4plus.param",
        ]);
        let models = list_models(dir.path());
        // "spanv2" sorts first, but the default is installed.
        assert_eq!(default_model_name(&models).as_deref(), Some(DEFAULT_MODEL));

        let dir = make_dir(&["spanv2.param", "realesrgan-x4plus.param"]);
        let models = list_models(dir.path());
        assert_eq!(
            default_model_name(&models).as_deref(),
            Some("realesrgan-x4plus")
        );

        assert_eq!(default_model_name(&[]), None);
    }

    #[test]
    fn resolve_preference_exact_then_x4_then_highest() {
        let dir = make_dir(&[
            "realesr-animevideov3-x2.param",
            "realesr-animevideov3-x3.param",
            "realesr-animevideov3-x4.param",
            "realesr-animevideov3-x5.param",
            "only-low-x2.param",
            "only-low-x3.param",
            "high-x5.param",
            "high-x9.param",
            "high-x10.param",
            "exact.param",
            "exact-x4.param",
            "other-exact-x8.param",
        ]);
        let p = dir.path();
        // -x4 wins over -x5 and any other variant.
        assert_eq!(
            resolve_model_param(p, "realesr-animevideov3").as_deref(),
            Some("realesr-animevideov3-x4")
        );
        // No x4: highest numeric variant.
        assert_eq!(
            resolve_model_param(p, "only-low").as_deref(),
            Some("only-low-x3")
        );
        assert_eq!(resolve_model_param(p, "high").as_deref(), Some("high-x10"));
        // Exact file wins over an existing -x4 variant.
        assert_eq!(resolve_model_param(p, "exact").as_deref(), Some("exact"));
        // Exact stem itself still resolves to itself.
        assert_eq!(
            resolve_model_param(p, "exact-x4").as_deref(),
            Some("exact-x4")
        );
        // "other-exact" has its own x8 variant; a different base name must
        // not pick it up through the `-x` prefix.
        assert_eq!(
            resolve_model_param(p, "other-exact").as_deref(),
            Some("other-exact-x8")
        );
        assert_eq!(resolve_model_param(p, "other"), None);
        // No file matches.
        assert_eq!(resolve_model_param(p, "ghost"), None);
    }

    #[test]
    fn resolve_ignores_non_numeric_and_non_param_candidates() {
        let dir = make_dir(&[
            "narrow-x2.param",
            "narrow-x2.bin",
            "narrow-x3.txt",
            "narrow-x2extra.param",
            "narrow-xabc.param",
        ]);
        assert_eq!(
            resolve_model_param(dir.path(), "narrow").as_deref(),
            Some("narrow-x2")
        );
        // Prefix must not bleed into a different base name.
        assert_eq!(resolve_model_param(dir.path(), "narro"), None);
        // A directory with the exact name is not a file.
        let dir2 = tempdir().unwrap();
        std::fs::create_dir(dir2.path().join("folder.param")).unwrap();
        assert_eq!(resolve_model_param(dir2.path(), "folder"), None);
    }

    #[test]
    fn resolve_zero_padded_x04_follows_old_constructed_stem() {
        let dir = make_dir(&["pad-x04.param"]);
        assert_eq!(
            resolve_model_param(dir.path(), "pad").as_deref(),
            Some("pad-x4")
        );
    }

    #[test]
    fn resolve_exact_requires_directory() {
        let dir = tempdir().unwrap();
        let missing = dir.path().join("nope");
        assert_eq!(resolve_model_param(&missing, "exact"), None);
    }

    #[test]
    fn model_entry_converts_to_api_info() {
        let entry = ModelEntry {
            name: "a".into(),
            display_name: "A".into(),
            max_scale: 4,
            description: "a (4x)".into(),
        };
        let info: crate::api_types::ModelInfo = (&entry).into();
        assert_eq!(info.name, "a");
        assert_eq!(info.display_name, "A");
        assert_eq!(info.max_scale, 4);
        assert_eq!(info.description, "a (4x)");
        let owned: crate::api_types::ModelInfo = entry.into();
        assert_eq!(owned.name, "a");
    }
}
