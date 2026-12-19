//! Real-asset integration tests for the media adapters (engine + ffmpeg).
//!
//! No mocks and no silent skips: every test asserts that the bundled tools and
//! sample assets exist, and fails loudly when they are missing. Each test gets
//! its own temporary "home" directory (a junction to the repository tools/
//! folder, so TMP and every intermediate/result live under the system temp
//! directory and never pollute the repository). Real engine and ffmpeg
//! processes are used throughout; outputs are verified with ffmpeg probes and
//! header reads.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use re4x_native::api_types::{Stage, UpscaleParams};
use re4x_native::ffmpeg;
use re4x_native::params::{validate_params, OutputKind, ParsedParams};
use re4x_native::paths::Home;
use re4x_native::pipeline;
use re4x_native::process;

/// Real engine/ffmpeg/Vulkan runs are serialised inside the test binary so
/// they do not fight over the GPU (the lib unit tests do not spawn real
/// tools, so they cannot interfere).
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

/// Temporary app root with <tmp>/tools junctioned to the repository tools/.
/// TMP/ and all outputs land in the temp directory. Drop removes the junction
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
        let tools = repo.join("tools");

        // Fail loudly (never skip) when a required real asset is missing.
        let required = [
            tools.join("realesrgan-ncnn-vulkan.exe"),
            tools.join("ffmpeg.exe"),
            tools.join("models").join("realesrgan-x4plus-anime.param"),
            tools.join("models").join("realesrgan-x4plus-anime.bin"),
            tools.join("models").join("realesr-animevideov3-x4.param"),
            tools.join("models").join("realesr-animevideov3-x4.bin"),
        ];
        for path in &required {
            assert!(path.is_file(), "required real asset is missing: {}", path.display());
        }

        let input1 = repo.join("test-data").join("input.jpg");
        let input2 = repo.join("test-data").join("input2.jpg");
        let source_video = repo.join("test-data").join("onepiece_demo.mp4");
        for path in [&input1, &input2, &source_video] {
            assert!(path.is_file(), "required test-data asset is missing: {}", path.display());
        }

        let dir = tempfile::tempdir().expect("create temp home");
        let tools_link = dir.path().join("tools");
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
        assert!(
            tools_link.join("ffmpeg.exe").is_file(),
            "tools junction does not resolve ({})",
            tools_link.display()
        );

        let home = Home::explicit(dir.path());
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
        // Remove only the junction itself; the repository tools/ must stay.
        if self.tools_link.exists() {
            let _ = Command::new("cmd")
                .args(["/C", "rmdir"])
                .arg(&self.tools_link)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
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

fn image_scale(home: &Home, model: &str, second: Option<&str>, ratio: f64, fmt: &str, scale: f64) -> ParsedParams {
    validate(home, OutputKind::Image, model, second, ratio, fmt, Some(scale), None, None, false)
}

fn image_dim(home: &Home, model: &str, second: Option<&str>, ratio: f64, fmt: &str, width: u32, height: u32, crop: bool) -> ParsedParams {
    validate(home, OutputKind::Image, model, second, ratio, fmt, None, Some(width), Some(height), crop)
}

fn video_scale(home: &Home, model: &str, second: Option<&str>, ratio: f64, fmt: &str, scale: f64) -> ParsedParams {
    validate(home, OutputKind::Video, model, second, ratio, fmt, Some(scale), None, None, false)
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
        assert!(event.progress <= 100, "progress above 100 at event {i}: {event:?}");
        assert!(
            event.progress >= last,
            "progress went backwards at event {i}: {event:?} (previous {last})"
        );
        last = event.progress;
    }
}

fn assert_done(events: &[Event]) {
    let last = events.last().unwrap_or_else(|| panic!("no progress events were reported"));
    assert_eq!(last.stage, Stage::Done, "last stage must be Done, got: {events:?}");
    assert_eq!(last.progress, 100, "Done must be reported with progress 100");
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
    assert!(output.is_file(), "clip was not created: {}", output.display());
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
    let results = pipeline::run_single(&th.home, tid, &th.input1.to_string_lossy(), &parsed, &report)
        .expect("single image upscale");
    assert_eq!(results.len(), 1);
    let path = PathBuf::from(&results[0].path);
    assert!(path.is_absolute(), "result path must be absolute: {}", path.display());
    assert_eq!(
        path.parent(),
        Some(th.home.tmp_dir().join("single").as_path()),
        "single output must live in TMP/single"
    );
    assert_eq!(results[0].filename, path.file_name().unwrap().to_string_lossy());
    let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
    let hex = stem.strip_prefix("out_").expect("single output name must start with out_");
    assert_eq!(hex.len(), 32, "out_<32 hex>: {stem}");
    assert!(
        hex.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
        "random hex must be lowercase: {hex}"
    );
    assert_eq!(path.extension().unwrap().to_string_lossy(), "png");
    assert!(path.is_file());
    assert_eq!(ffmpeg::image_dimensions(&path).expect("output dimensions"), (440, 440));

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
    let results = pipeline::run_single(&th.home, "d1f00001", &th.input1.to_string_lossy(), &parsed, &report)
        .expect("dimension contain");
    assert_eq!(results.len(), 1);
    let path = PathBuf::from(&results[0].path);
    assert_eq!(ffmpeg::image_dimensions(&path).unwrap(), (400, 400));

    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::Upscaling);
    assert_no_stage(&events, Stage::Blending);
    let first_resize = events.iter().position(|e| e.stage == Stage::Resizing).expect("Resizing stage");
    let last_upscale = events.iter().rposition(|e| e.stage == Stage::Upscaling).expect("Upscaling stage");
    assert!(last_upscale < first_resize, "engine upscale must precede ffmpeg resize");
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
    let results = pipeline::run_single(&th.home, "d1f00002", &th.input1.to_string_lossy(), &parsed, &report)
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
    let parsed = image_scale(&th.home, "realesrgan-x4plus-anime", Some("realesr-animevideov3"), 0.5, "png", 2.0);
    assert_eq!(parsed.model, "realesrgan-x4plus-anime");
    assert_eq!(parsed.model2.as_deref(), Some("realesr-animevideov3-x4"));
    let rec = Recorder::new();
    let report = rec.callback();
    let results = pipeline::run_single(&th.home, "b1e0d001", &th.input1.to_string_lossy(), &parsed, &report)
        .expect("two-model blend at ratio 0.5");
    assert_eq!(results.len(), 1);
    let out = PathBuf::from(&results[0].path);
    assert_eq!(ffmpeg::image_dimensions(&out).unwrap(), (440, 440));
    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::Blending);
    assert_no_image_intermediates(&th.home);

    // 1.0: both model passes run, then blend copies the second output through.
    let parsed_one = image_scale(&th.home, "realesrgan-x4plus-anime", Some("realesr-animevideov3"), 1.0, "png", 1.0);
    let rec_one = Recorder::new();
    let report_one = rec_one.callback();
    let results_one = pipeline::run_single(&th.home, "b1e0d002", &th.input1.to_string_lossy(), &parsed_one, &report_one)
        .expect("blend at ratio 1.0");
    let out_one = PathBuf::from(&results_one[0].path);
    assert_eq!(ffmpeg::image_dimensions(&out_one).unwrap(), (220, 220));
    let events_one = rec_one.events();
    assert_done(&events_one);
    assert_has_stage(&events_one, Stage::Blending);
    assert_no_image_intermediates(&th.home);

    // 0.0: the legacy condition (mix_ratio > 0) skips the blend path entirely.
    let parsed_zero = image_scale(&th.home, "realesrgan-x4plus-anime", Some("realesr-animevideov3"), 0.0, "png", 2.0);
    let rec_zero = Recorder::new();
    let report_zero = rec_zero.callback();
    let results_zero = pipeline::run_single(&th.home, "b1e0d003", &th.input1.to_string_lossy(), &parsed_zero, &report_zero)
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
    assert!(fs::metadata(&same).unwrap().len() > 1000, "blended output is suspiciously small");

    // input1 is 220x220 and input2 is 256x256: the scale+pad branch.
    let mixed = tmp.join("blend_mixed.png");
    ffmpeg::blend(&th.home, &th.input1, &th.input2, &mixed, 0.5).expect("blend different dimensions");
    assert_eq!(ffmpeg::image_dimensions(&mixed).unwrap(), (220, 220));
    assert!(fs::metadata(&mixed).unwrap().len() > 1000);

    // Ratio extremes are pure copies of the chosen input, without ffmpeg.
    let zero = tmp.join("blend_zero.png");
    ffmpeg::blend(&th.home, &th.input1, &th.input2, &zero, 0.0).expect("blend ratio 0");
    assert_eq!(fs::read(&zero).unwrap(), fs::read(&th.input1).unwrap(), "ratio 0 must copy A verbatim");
    let one = tmp.join("blend_one.png");
    ffmpeg::blend(&th.home, &th.input1, &th.input2, &one, 1.0).expect("blend ratio 1");
    assert_eq!(fs::read(&one).unwrap(), fs::read(&th.input2).unwrap(), "ratio 1 must copy B verbatim");
    let negative = tmp.join("blend_negative.png");
    ffmpeg::blend(&th.home, &th.input1, &th.input2, &negative, -0.25).expect("blend negative ratio");
    assert_eq!(fs::read(&negative).unwrap(), fs::read(&th.input1).unwrap(), "ratio < 0 must copy A verbatim");
    let over = tmp.join("blend_over.png");
    ffmpeg::blend(&th.home, &th.input1, &th.input2, &over, 1.25).expect("blend ratio > 1");
    assert_eq!(fs::read(&over).unwrap(), fs::read(&th.input2).unwrap(), "ratio > 1 must copy B verbatim");

    let missing = tmp.join("missing.png");
    let err = ffmpeg::blend(&th.home, &tmp.join("nope.jpg"), &th.input1, &missing, 0.5).unwrap_err();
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
    let results = pipeline::run_files(&th.home, tid, &files, &parsed, &report).expect("batch files");
    assert_eq!(results.len(), 2, "a missing input is ignored like legacy submit_files");

    let dir = th.home.tmp_dir().join("results").join(tid);
    assert_eq!(results[0].filename, "input_x2.png");
    assert_eq!(results[1].filename, "input2_x2.png");
    assert_eq!(PathBuf::from(&results[0].path), dir.join("input_x2.png"));
    assert_eq!(PathBuf::from(&results[1].path), dir.join("input2_x2.png"));
    assert_eq!(ffmpeg::image_dimensions(Path::new(&results[0].path)).unwrap(), (440, 440));
    assert_eq!(ffmpeg::image_dimensions(Path::new(&results[1].path)).unwrap(), (512, 512));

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
    assert_eq!(results.len(), 2, "only the two real image files are processed");
    assert_eq!(results[0].filename, "a_x2.png");
    assert_eq!(results[1].filename, "b_x2.png");
    for result in &results {
        let path = PathBuf::from(&result.path);
        assert!(path.is_absolute());
        assert_eq!(path.parent(), Some(dir_out.as_path()), "custom output dir must be used");
        assert!(path.is_file());
        assert_eq!(result.filename, path.file_name().unwrap().to_string_lossy());
    }
    assert_eq!(ffmpeg::image_dimensions(Path::new(&results[0].path)).unwrap(), (440, 440));
    assert_eq!(ffmpeg::image_dimensions(Path::new(&results[1].path)).unwrap(), (512, 512));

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
    assert_eq!(info.fps, 23.98, "demo video fps (parsed from ffmpeg stderr)");
    let duration = info.duration.expect("demo video duration");
    assert!((duration - 7.55).abs() < 0.06, "demo video duration: {duration}");

    assert!(
        ffmpeg::detect_realesrgan_filter(&th.home),
        "the bundled ffmpeg must register the in-process realesrgan filter"
    );
    assert!(ffmpeg::detect_realesrgan_filter(&th.home), "second detection is served from the cache");

    let probe = ffmpeg_probe(&th.home, &th.source_video);
    assert!(probe.contains("Audio: aac"), "demo video must carry AAC audio: {probe}");
}

#[test]
fn video_single_pass_mp4_preserves_audio_and_uses_realesrgan_filter() {
    let _serial = serial();
    let th = TestHome::new();
    assert!(
        ffmpeg::detect_realesrgan_filter(&th.home),
        "bundled ffmpeg must register the realesrgan filter for the single-pass test"
    );

    // A short remuxed clip of the real demo video (audio stream copied), to
    // keep the real filter run reasonable.
    let clip = th.dir.path().join("short.mp4");
    make_clip(&th.home, &th.source_video, &clip, &["-t", "0.8", "-c", "copy", "-movflags", "+faststart"]);
    let clip_probe = ffmpeg_probe(&th.home, &clip);
    assert!(clip_probe.contains("Audio: aac"), "clip must carry audio: {clip_probe}");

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
        th.home.tmp_dir().join("results").join(tid).join("output.mp4"),
        "video output must live at TMP/results/<task_id>/output.mp4"
    );
    assert!(out.is_file(), "output video missing: {}", out.display());

    // 640x480 @ 2x -> 1280x960 (even-sized); real picture content.
    let info = ffmpeg::probe_video_info(&th.home, &out);
    assert_eq!((info.width, info.height), (Some(1280), Some(960)), "upscaled video dimensions");
    let probe = ffmpeg_probe(&th.home, &out);
    assert!(probe.contains("Video: h264"), "output must be libx264: {probe}");
    assert!(probe.contains("Audio: aac"), "the original audio stream must be preserved: {probe}");
    assert!(probe.contains("1280x960"), "ffmpeg probe must see the upscaled dimensions: {probe}");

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
    make_clip(&th.home, &th.source_video, &clip, &["-t", "0.45", "-c", "copy", "-movflags", "+faststart"]);

    let parsed = video_scale(&th.home, "", None, 0.5, "gif", 2.0);
    let rec = Recorder::new();
    let report = rec.callback();
    let tid = "e1e1e1e2";
    let results = pipeline::run_video(&th.home, tid, &clip.to_string_lossy(), &parsed, &report)
        .expect("single-pass gif video upscale");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].filename, "output.gif");
    let out = PathBuf::from(&results[0].path);
    assert_eq!(out, th.home.tmp_dir().join("results").join(tid).join("output.gif"));
    assert!(out.is_file());

    let bytes = fs::read(&out).unwrap();
    assert!(
        bytes.starts_with(b"GIF89a") || bytes.starts_with(b"GIF87a"),
        "output must be a real GIF file (header: {:?})",
        &bytes[..bytes.len().min(6)]
    );
    assert_eq!(ffmpeg::image_dimensions(&out).unwrap(), (1280, 960), "GIF dimensions @ 2x");
    // The bundled whitelist ffmpeg is an encoder-only build (no GIF demuxer),
    // so verify the produced GIF structurally: complete data sub-blocks, the
    // 0x3B trailer, and several frame descriptors. A broken or empty encoding
    // would fail the trailer/sub-block walk or contain no frames.
    let frames = gif_frame_count(&bytes).expect("GIF structure must be complete (sub-blocks + 0x3B trailer)");
    assert!(frames >= 2, "GIF should contain several frames, parsed {frames}");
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
    make_clip(&th.home, &th.source_video, &clip, &["-t", "0.45", "-c", "copy", "-movflags", "+faststart"]);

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
    assert_eq!(out, th.home.tmp_dir().join("results").join(tid).join("output.mp4"));
    assert!(out.is_file());

    let info = ffmpeg::probe_video_info(&th.home, &out);
    assert_eq!((info.width, info.height), (Some(320), Some(180)), "cover-crop target must be exact");
    let probe = ffmpeg_probe(&th.home, &out);
    assert!(probe.contains("Video: h264"), "dimension video must be libx264: {probe}");
    assert!(probe.contains("Audio: aac"), "video dimension mode must preserve audio: {probe}");

    let frame = th.dir.path().join("dim_video_frame.png");
    assert_eq!(extract_first_frame(&th.home, &out, &frame), (320, 180));
    let frame_len = fs::metadata(&frame).unwrap().len();
    assert!(frame_len > 5_000, "dimension video frame looks black / empty (PNG only {frame_len} bytes)");

    let events = rec.events();
    assert_done(&events);
    assert_has_stage(&events, Stage::UpscalingVideo);
    assert_no_frame_intermediates(&th.home, tid);
    assert_no_image_intermediates(&th.home);
}

#[test]
fn legacy_two_pass_fallback_runs_frames_engine_resize_merge() {
    let _serial = serial();
    let th = TestHome::new();

    // Tiny low-resolution clip: the legacy path runs a directory batch of
    // 4x-upscaled frames through the real engine, so keep the frame count low.
    let clip = th.dir.path().join("tiny.mp4");
    make_clip(
        &th.home,
        &th.source_video,
        &clip,
        &[
            "-t", "0.4",
            "-vf", "scale=160:120",
            "-r", "10",
            "-c:v", "libx264",
            "-preset", "ultrafast",
            "-crf", "30",
            "-pix_fmt", "yuv420p",
            "-c:a", "copy",
            "-movflags", "+faststart",
        ],
    );
    let clip_probe = ffmpeg_probe(&th.home, &clip);
    assert!(clip_probe.contains("Video: h264"), "tiny clip video: {clip_probe}");
    assert!(clip_probe.contains("Audio: aac"), "tiny clip must keep audio: {clip_probe}");
    let clip_info = ffmpeg::probe_video_info(&th.home, &clip);
    assert_eq!((clip_info.width, clip_info.height), (Some(160), Some(120)));

    let parsed = video_scale(&th.home, "", None, 0.5, "mp4", 2.0);
    let rec = Recorder::new();
    let report = rec.callback();
    let tid = "f00df00d";
    // Some(false) forces the legacy two-pass path regardless of detection.
    let results = pipeline::run_video_with_filter(
        &th.home,
        tid,
        &clip.to_string_lossy(),
        &parsed,
        &report,
        Some(false),
    )
    .expect("legacy two-pass video upscale");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].filename, "output.mp4");
    let out = PathBuf::from(&results[0].path);
    assert_eq!(out, th.home.tmp_dir().join("results").join(tid).join("output.mp4"));
    assert!(out.is_file(), "legacy output missing: {}", out.display());

    // 160x120 @ 2x -> 320x240, libx264 with the source audio copied back in.
    let info = ffmpeg::probe_video_info(&th.home, &out);
    assert_eq!((info.width, info.height), (Some(320), Some(240)), "legacy output dimensions");
    let probe = ffmpeg_probe(&th.home, &out);
    assert!(probe.contains("Video: h264"), "legacy output must be libx264: {probe}");
    assert!(probe.contains("Audio: aac"), "legacy merge must preserve the source audio: {probe}");

    let frame = th.dir.path().join("legacy_frame.png");
    assert_eq!(extract_first_frame(&th.home, &out, &frame), (320, 240));
    let frame_len = fs::metadata(&frame).unwrap().len();
    assert!(frame_len > 5_000, "legacy frame looks black / empty (PNG only {frame_len} bytes)");

    let events = rec.events();
    assert_done(&events);
    for stage in [
        Stage::ExtractingFrames,
        Stage::UpscalingFrames,
        Stage::ResizingFrames,
        Stage::Merging,
    ] {
        assert_has_stage(&events, stage);
    }
    let up: Vec<&Event> = events
        .iter()
        .filter(|e| e.stage == Stage::UpscalingFrames)
        .collect();
    let total = up
        .iter()
        .find_map(|e| e.total)
        .expect("UpscalingFrames must report stage_total");
    assert!((1..=20).contains(&total), "unexpected frame count: {total}");
    assert!(up.iter().all(|e| e.total == Some(total)));
    assert!(up.iter().any(|e| e.done == Some(0)), "engine progress must start at 0: {up:?}");
    assert!(
        up.iter().any(|e| e.done == Some(total)),
        "final engine progress callback must report all {total} frames done: {up:?}"
    );
    assert!(
        up.iter().all(|e| e.progress >= 8 && e.progress <= 70),
        "frame-upscale progress must stay in the legacy 8..=70 band: {up:?}"
    );
    let resizing: Vec<&Event> = events
        .iter()
        .filter(|e| e.stage == Stage::ResizingFrames)
        .collect();
    assert!(
        resizing.iter().any(|e| e.done == Some(total)),
        "frame resizing must report {total}/{total}: {resizing:?}"
    );
    assert_no_frame_intermediates(&th.home, tid);
    assert_no_image_intermediates(&th.home);
}
