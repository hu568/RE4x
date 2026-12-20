//! Native file dialogs (rfd) for the `Re4x` module.
//!
//! rfd shows a native modal dialog: a Win32 dialog on Windows and an XDG
//! desktop portal dialog on Linux/BSD (rfd's default xdg-portal + async-std
//! features, no GTK3 link dependency). Each dialog blocks its calling thread,
//! so every dialog is executed on one of NSH runtime's blocking threads via
//! `blocking(...)` and never on the engine thread. Cancelling returns an empty
//! list / `None`; only a thread failure (panic) becomes an `Err`.

use std::path::Path;

use nsh_core::prelude::*;
use rfd::FileDialog;

use crate::params::{IMAGE_EXTENSIONS, VIDEO_EXTENSIONS, VIDEO_FORMATS};

/// Which extension filter a save dialog gets, derived from the suggested name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveFilter {
    Image,
    Video,
    Both,
}

/// Strip leading dots: rfd wants bare extensions (`jpg`), the shared constants
/// carry them (`.jpg`) for suffix comparison across the backend and TSX.
fn bare(exts: &[&'static str]) -> Vec<&'static str> {
    exts.iter().map(|ext| ext.trim_start_matches('.')).collect()
}

fn image_filter_extensions() -> Vec<&'static str> {
    bare(IMAGE_EXTENSIONS)
}

fn video_filter_extensions() -> Vec<&'static str> {
    bare(VIDEO_EXTENSIONS)
}

/// Extensions offered when saving a video result: every video input extension
/// plus the video outputs (mp4 / mov / gif). GIF is output-only, so it appears
/// here but never in the input picker filter.
fn video_save_filter_extensions() -> Vec<&'static str> {
    let mut exts = video_filter_extensions();
    for format in VIDEO_FORMATS {
        if !exts.contains(format) {
            exts.push(format);
        }
    }
    exts
}

/// True when the name ends in one of the video output formats (mp4/mov/gif).
fn has_video_output_extension(path: &Path) -> bool {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some(ext) => VIDEO_FORMATS
            .iter()
            .any(|format| format.eq_ignore_ascii_case(ext)),
        None => false,
    }
}

/// Pick the filter for a save dialog from the suggested file name.
pub fn save_filter_for(suggested_name: &str) -> SaveFilter {
    let trimmed = suggested_name.trim();
    if trimmed.is_empty() {
        return SaveFilter::Image;
    }
    let path = Path::new(trimmed);
    if crate::params::is_image_path(path) {
        SaveFilter::Image
    } else if crate::params::is_video_path(path) || has_video_output_extension(path) {
        SaveFilter::Video
    } else {
        SaveFilter::Both
    }
}

fn apply_image_filter(dialog: FileDialog) -> FileDialog {
    dialog.add_filter("Image files", &image_filter_extensions())
}

fn apply_video_filter(dialog: FileDialog) -> FileDialog {
    dialog.add_filter("Video files", &video_filter_extensions())
}

fn apply_video_save_filter(dialog: FileDialog) -> FileDialog {
    dialog.add_filter("Video files", &video_save_filter_extensions())
}

fn show_images(multiple: bool) -> Result<Vec<String>, String> {
    let mut dialog = apply_image_filter(FileDialog::new().set_title("选择图片"));
    if multiple {
        dialog = dialog.set_title("选择图片（可多选）");
    }
    let picked: Option<Vec<std::path::PathBuf>> = if multiple {
        dialog.pick_files()
    } else {
        dialog.pick_file().map(|path| vec![path])
    };
    Ok(picked
        .unwrap_or_default()
        .into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect())
}

fn show_video() -> Result<Option<String>, String> {
    let picked = apply_video_filter(FileDialog::new().set_title("选择视频")).pick_file();
    Ok(picked.map(|path| path.to_string_lossy().into_owned()))
}

fn show_directory() -> Result<Option<String>, String> {
    let picked = FileDialog::new().set_title("选择文件夹").pick_folder();
    Ok(picked.map(|path| path.to_string_lossy().into_owned()))
}

fn show_save(suggested_name: String) -> Result<Option<String>, String> {
    let trimmed = suggested_name.trim();
    let file_name = if trimmed.is_empty() {
        "output.png"
    } else {
        trimmed
    };
    let mut dialog = FileDialog::new()
        .set_title("另存为")
        .set_file_name(file_name);
    dialog = match save_filter_for(file_name) {
        SaveFilter::Image => apply_image_filter(dialog),
        SaveFilter::Video => apply_video_save_filter(dialog),
        SaveFilter::Both => apply_video_save_filter(apply_image_filter(dialog)),
    };
    let picked = dialog.save_file();
    Ok(picked.map(|path| path.to_string_lossy().into_owned()))
}

fn dialog_failed(action: &str, error: impl std::fmt::Display) -> String {
    format!("{action}失败：{error}")
}

/// Open the image picker; `multiple` allows selecting several files at once.
/// Resolves to the selected absolute paths (empty when cancelled).
pub async fn pick_images(multiple: bool) -> Result<Vec<String>, String> {
    blocking(move || show_images(multiple))
        .await
        .map_err(|error| dialog_failed("打开图片选择对话框", error))?
}

/// Open the video picker; resolves to `None` when cancelled.
pub async fn pick_video() -> Result<Option<String>, String> {
    blocking(show_video)
        .await
        .map_err(|error| dialog_failed("打开视频选择对话框", error))?
}

/// Open the folder picker; resolves to `None` when cancelled.
pub async fn pick_directory() -> Result<Option<String>, String> {
    blocking(show_directory)
        .await
        .map_err(|error| dialog_failed("打开文件夹选择对话框", error))?
}

/// Open the native save dialog with `suggested_name` pre-filled and an image or
/// video filter chosen from its extension. Resolves to `None` when cancelled.
pub async fn pick_save_path(suggested_name: String) -> Result<Option<String>, String> {
    blocking(move || show_save(suggested_name))
        .await
        .map_err(|error| dialog_failed("打开保存对话框", error))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_strip_the_leading_dot() {
        let exts = image_filter_extensions();
        assert_eq!(exts.len(), IMAGE_EXTENSIONS.len());
        assert!(exts.iter().all(|ext| !ext.starts_with('.')));
        assert!(exts.contains(&"jpg"));
        assert!(exts.contains(&"jpeg"));
        assert!(exts.contains(&"tiff"));
        assert!(exts.contains(&"webp"));
        assert!(!exts.contains(&"gif"));
        let videos = video_filter_extensions();
        assert!(videos.contains(&"mp4"));
        assert!(videos.contains(&"mkv"));
        assert!(videos.contains(&"webm"));
        // GIF is output-only: absent from the input picker, present when saving.
        assert!(!videos.contains(&"gif"));
        let video_saves = video_save_filter_extensions();
        assert!(video_saves.contains(&"gif"));
        assert!(video_saves.contains(&"mp4"));
        assert!(video_saves.contains(&"mov"));
        assert!(video_saves.contains(&"mkv"));
        // No duplicate when an extension is both an input and an output format.
        assert_eq!(video_saves.iter().filter(|ext| **ext == "mp4").count(), 1);
    }

    #[test]
    fn save_filter_follows_the_suggested_name() {
        assert_eq!(save_filter_for("result.png"), SaveFilter::Image);
        assert_eq!(save_filter_for("PHOTO.JPG"), SaveFilter::Image);
        assert_eq!(save_filter_for("clip.mp4"), SaveFilter::Video);
        assert_eq!(save_filter_for("clip.GIF"), SaveFilter::Video);
        assert_eq!(save_filter_for("result.gif"), SaveFilter::Video);
        assert_eq!(save_filter_for("clip.mkv"), SaveFilter::Video);
        assert_eq!(save_filter_for("output.mov"), SaveFilter::Video);
        // A name without a recognised extension offers both filters.
        assert_eq!(save_filter_for("output"), SaveFilter::Both);
        assert_eq!(save_filter_for(""), SaveFilter::Image);
        assert_eq!(save_filter_for("archive.zip"), SaveFilter::Both);
    }
}
