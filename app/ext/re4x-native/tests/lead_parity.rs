//! Lead-owned parity capture: re-run the 11 old-implementation baseline cases
//! (`PLAN/baseline_capture.py`) through the new Rust pipelines and copy the
//! outputs to `PLAN/baseline/new/<key>/` for `PLAN/parity_compare.py`.
//!
//! Ignored by default (writes into the repo's PLAN/ and runs the real engine for
//! minutes). Run explicitly:
//!   cargo test --manifest-path app/ext/re4x-native/Cargo.toml --test lead_parity -- --ignored --nocapture

use std::fs;
use std::path::{Path, PathBuf};

use re4x_native::api_types::{Stage, TaskResult, UpscaleParams};
use re4x_native::params::{OutputKind, ParsedParams, validate_params};
use re4x_native::paths::Home;
use re4x_native::pipeline;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("repo root")
}

fn raw(model: &str, format: &str) -> UpscaleParams {
    UpscaleParams {
        model: model.to_string(),
        second_model: None,
        mix_ratio: 0.5,
        output_format: format.to_string(),
        scale: None,
        width: None,
        height: None,
        crop: false,
    }
}

fn parsed(home: &Home, kind: OutputKind, raw: &UpscaleParams) -> ParsedParams {
    validate_params(&home.models_dir(), raw, kind).expect("params validate")
}

fn reset_new_dir(key: &str) -> PathBuf {
    let dir = repo_root()
        .join("PLAN")
        .join("baseline")
        .join("new")
        .join(key);
    if dir.exists() {
        let _ = fs::remove_dir_all(&dir);
    }
    fs::create_dir_all(&dir).expect("create new output dir");
    dir
}

fn copy_results(results: &[TaskResult], dir: &Path) {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir).expect("create copy dir");
    for r in results {
        let src = Path::new(&r.path);
        let dst = dir.join(&r.filename);
        fs::copy(src, &dst)
            .unwrap_or_else(|e| panic!("copy {} -> {}: {e}", src.display(), dst.display()));
        println!("copied {} -> {}", r.path, dst.display());
    }
}

fn report(_stage: Stage, _progress: u32, _done: Option<u32>, _total: Option<u32>) {}

fn single(key: &str, task_id: &str, input: &str, raw_params: &UpscaleParams) {
    let root = repo_root();
    let home = Home::explicit(&root);
    let parsed = parsed(&home, OutputKind::Image, raw_params);
    let input = root.join(input).to_string_lossy().into_owned();
    println!("=== {key} ===");
    let results = pipeline::run_single(&home, task_id, &input, &parsed, &report)
        .unwrap_or_else(|e| panic!("{key}: {e}"));
    let dir = reset_new_dir(key);
    copy_results(&results, &dir);
}

#[test]
#[ignore = "manual parity capture (long, writes PLAN/baseline/new)"]
fn capture_all_baseline_cases() {
    let root = repo_root();
    let home = Home::explicit(&root);
    let img = root
        .join("test-data")
        .join("input.jpg")
        .to_string_lossy()
        .into_owned();
    let img2 = root
        .join("test-data")
        .join("input2.jpg")
        .to_string_lossy()
        .into_owned();
    let vid = root
        .join("test-data")
        .join("onepiece_demo.mp4")
        .to_string_lossy()
        .into_owned();

    // 1. single, default anime, 2x, png
    let mut p = raw("realesrgan-x4plus-anime", "png");
    p.scale = Some(2.0);
    single("single_anime_x2", "a1000001", &img, &p);

    // 2. single, x4plus, 4x, jpg
    let mut p = raw("realesrgan-x4plus", "jpg");
    p.scale = Some(4.0);
    single("single_x4plus_x4_jpg", "a1000002", &img, &p);

    // 3. single, anime, 8x, png
    let mut p = raw("realesrgan-x4plus-anime", "png");
    p.scale = Some(8.0);
    single("single_x8", "a1000003", &img, &p);

    // 4. single, dimension contain 800x600
    let mut p = raw("realesrgan-x4plus-anime", "png");
    p.width = Some(800);
    p.height = Some(600);
    single("single_dim_contain", "a1000004", &img, &p);

    // 5. single, dimension cover/crop 800x600
    let mut p = raw("realesrgan-x4plus-anime", "png");
    p.width = Some(800);
    p.height = Some(600);
    p.crop = true;
    single("single_dim_cover", "a1000005", &img, &p);

    // 6. single blend, ratio 0.5, 2x
    let mut p = raw("realesrgan-x4plus-anime", "png");
    p.second_model = Some("realesrgan-x4plus".to_string());
    p.mix_ratio = 0.5;
    p.scale = Some(2.0);
    single("single_blend", "a1000006", &img, &p);

    // 7. single blend, ratio 1.0 (copy B), 2x
    let mut p = raw("realesrgan-x4plus-anime", "png");
    p.second_model = Some("realesrgan-x4plus".to_string());
    p.mix_ratio = 1.0;
    p.scale = Some(2.0);
    single("single_blend_ratio1", "a1000007", &img, &p);

    // 8. batch x2, png
    println!("=== batch_x2 ===");
    let mut p = raw("realesrgan-x4plus-anime", "png");
    p.scale = Some(2.0);
    let pp = parsed(&home, OutputKind::Image, &p);
    let results = pipeline::run_files(
        &home,
        "a1000008",
        &[img.clone(), img2.clone()],
        &pp,
        &report,
    )
    .expect("batch run");
    copy_results(&results, &reset_new_dir("batch_x2"));

    // 9. directory, dimension contain 512x512, jpg, custom output dir
    println!("=== dir_dim_contain ===");
    let mut p = raw("realesrgan-x4plus-anime", "jpg");
    p.width = Some(512);
    p.height = Some(512);
    let pp = parsed(&home, OutputKind::Image, &p);
    let out_dir = reset_new_dir("dir_dim_contain");
    let input_dir = root.join("test-data").to_string_lossy().into_owned();
    let out_str = out_dir.to_string_lossy().into_owned();
    let results =
        pipeline::run_directory(&home, "a1000009", &input_dir, Some(&out_str), &pp, &report)
            .expect("directory run");
    println!(
        "directory produced {} result(s) in {}",
        results.len(),
        out_dir.display()
    );

    // 10. video 2x mp4 (single-pass realesrgan filter)
    println!("=== video_x2 ===");
    let mut p = raw("realesrgan-x4plus-anime", "mp4");
    p.scale = Some(2.0);
    let pp = parsed(&home, OutputKind::Video, &p);
    let results = pipeline::run_video(&home, "a1000010", &vid, &pp, &report).expect("video mp4");
    copy_results(&results, &reset_new_dir("video_x2"));

    // 11. video gif 2x
    println!("=== video_gif ===");
    let mut p = raw("realesrgan-x4plus-anime", "gif");
    p.scale = Some(2.0);
    let pp = parsed(&home, OutputKind::Video, &p);
    let results = pipeline::run_video(&home, "a1000011", &vid, &pp, &report).expect("video gif");
    copy_results(&results, &reset_new_dir("video_gif"));

    println!("ALL 11 PARITY CASES CAPTURED");
}
