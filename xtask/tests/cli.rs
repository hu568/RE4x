//! CLI-level tests for xtask: version editing and release assembly do not
//! need NSH or the app; check/test are exercised against the real toolchain
//! manually and in CI.

use std::fs::{self, File};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use zip::ZipArchive;

fn temp_root(tag: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("re4x-xtask-{tag}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("--root")
        .arg(root)
        .args(args)
        .output()
        .expect("run xtask")
}

fn ok(root: &Path, args: &[&str]) -> String {
    let out = run(root, args);
    assert!(
        out.status.success(),
        "xtask {:?} failed ({})\nstdout:\n{}\nstderr:\n{}",
        args,
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::new();
    for b in digest.iter() {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

const TOOL_FILES: [(&str, &[u8]); 5] = [
    ("ffmpeg.exe", b"ffmpeg bytes"),
    ("realesrgan-ncnn-vulkan.exe", b"engine bytes"),
    ("vcomp140.dll", b"dll bytes"),
    ("models/a.bin", b"model a"),
    ("models/b.param", b"param b"),
];

/// Lay out a fake repository root: app/nsh.json, a prebuilt fake NSH output
/// directory, fake tools + PLAN baseline, and the docs. Returns the baseline text.
fn make_fake_project(root: &Path) -> String {
    fs::create_dir_all(root.join("app")).unwrap();
    fs::write(
        root.join("app").join("nsh.json"),
        "{\n  \"name\": \"RE4x SD Enhance\",\n  \"version\": \"3.0.0\",\n  \"build\": 1\n}\n",
    )
    .unwrap();
    let pkg = root.join("release").join(".nsh-out").join("RE4x SD Enhance");
    fs::create_dir_all(pkg.join("nsh").join("assets")).unwrap();
    fs::write(pkg.join("RE4x SD Enhance.exe"), b"MZ fake exe").unwrap();
    fs::write(pkg.join("nsh").join("app.json"), "{\"version\":\"3.0.0\"}").unwrap();
    fs::write(pkg.join("nsh").join("bundle.nshc"), b"bytecode").unwrap();
    fs::write(pkg.join("nsh").join("assets").join("note.txt"), b"asset").unwrap();
    // NSH always ships the DirectX shader compiler for a runner that links its
    // shader feature; RE4x mounts no Shader, so `xtask package` must drop these
    // from the assembled release (and therefore from the zip).
    fs::write(pkg.join("dxcompiler.dll"), b"fake dxcompiler").unwrap();
    for name in [
        "dxcompiler.LICENSE-LLVM.txt",
        "dxcompiler.LICENSE-MIT.txt",
        "dxcompiler.LICENSE-MS.txt",
    ] {
        fs::write(pkg.join(name), b"license").unwrap();
    }
    // NSH writes its own slim zip beside the app directory; it must not be copied.
    fs::write(root.join("release").join(".nsh-out").join("RE4x SD Enhance.zip"), b"nsh slim zip").unwrap();

    let tools = root.join("tools");
    let mut baseline = String::new();
    for (rel, bytes) in TOOL_FILES {
        let path = tools.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        let rel_win = rel.replace('/', "\\");
        baseline.push_str(&format!("{}  tools\\{}\n", sha256_hex(bytes), rel_win));
    }
    fs::create_dir_all(root.join("PLAN")).unwrap();
    fs::write(root.join("PLAN").join("tools-baseline.sha256"), &baseline).unwrap();

    fs::write(root.join("README.md"), "readme").unwrap();
    fs::write(root.join("LICENSE"), "gpl").unwrap();
    fs::write(root.join("RELEASE_INFO.txt"), "v3.0.0 layout").unwrap();
    fs::write(root.join("CHANGELOG.md"), "log").unwrap();
    baseline
}

#[test]
fn version_prints_sets_and_bumps_build_preserving_file() {
    let root = temp_root("version");
    fs::create_dir_all(root.join("app")).unwrap();
    let original = "{\n  \"name\": \"RE4x SD Enhance\",\n  \"id\": \"com.hu568.re4x\",\n  \"version\": \"3.0.0\",\n  \"build\": 1,\n  \"nested\": {\n    \"version\": \"0.0.1\",\n    \"build\": 7\n  }\n}\n";
    let nsh_json = root.join("app").join("nsh.json");
    fs::write(&nsh_json, original).unwrap();

    assert_eq!(ok(&root, &["version"]).trim(), "3.0.0");

    let out = ok(&root, &["version", "3.1.0"]);
    assert!(out.contains("version 3.0.0 -> 3.1.0"), "{out}");
    assert!(out.contains("build 1 -> 2"), "{out}");
    let text = fs::read_to_string(&nsh_json).unwrap();
    assert!(text.contains("\"version\": \"3.1.0\","));
    assert!(text.contains("\"build\": 2,"));
    assert!(text.contains("\"version\": \"0.0.1\""));
    assert!(text.contains("\"build\": 7"));
    assert_eq!(ok(&root, &["version"]).trim(), "3.1.0");

    ok(&root, &["version", "--build", "9"]);
    let text = fs::read_to_string(&nsh_json).unwrap();
    assert!(text.contains("\"build\": 9,"));
    assert!(text.contains("\"version\": \"3.1.0\","));

    ok(&root, &["version", "4.0.0", "--build", "12"]);
    let text = fs::read_to_string(&nsh_json).unwrap();
    assert!(text.contains("\"version\": \"4.0.0\","));
    assert!(text.contains("\"build\": 12,"));

    // Invalid versions are rejected and leave the file untouched.
    let bad = run(&root, &["version", "4.1"]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("X.Y.Z"));
    assert_eq!(fs::read_to_string(&nsh_json).unwrap(), text);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn package_skip_build_assembles_release_and_zip() {
    let root = temp_root("package");
    make_fake_project(&root);

    let stdout = ok(&root, &["package", "--skip-build"]);
    assert!(stdout.contains("校验通过"), "{stdout}");
    assert!(stdout.contains("sha256"), "{stdout}");

    let top = "RE4x-SD-Enhance-v3.0.0";
    let stage = root.join("release").join(top);
    assert!(stage.join("RE4x SD Enhance.exe").is_file());
    assert!(!stage.join("RE4x SD Enhance.zip").exists(), "NSH's own zip must not be part of the release");
    assert!(!stage.join("dxcompiler.dll").exists(), "the unused shader compiler must not be shipped");
    for name in ["dxcompiler.LICENSE-LLVM.txt", "dxcompiler.LICENSE-MIT.txt", "dxcompiler.LICENSE-MS.txt"] {
        assert!(!stage.join(name).exists(), "{name} must not be shipped");
    }
    // NSH's own output is left intact: only the assembled release drops these.
    assert!(root.join("release").join(".nsh-out").join("RE4x SD Enhance").join("dxcompiler.dll").is_file());
    assert!(stdout.contains("剔除本应用不用的 NSH 运行时文件: dxcompiler.dll"), "{stdout}");
    assert_eq!(fs::read(stage.join("tools").join("ffmpeg.exe")).unwrap(), b"ffmpeg bytes");
    assert_eq!(fs::read(stage.join("tools").join("models").join("b.param")).unwrap(), b"param b");
    for doc in ["README.md", "LICENSE", "RELEASE_INFO.txt", "CHANGELOG.md"] {
        assert!(stage.join(doc).is_file(), "missing doc {doc}");
    }

    let zip_path = root.join("release").join(format!("{top}.zip"));
    let file = File::open(&zip_path).unwrap();
    let mut archive = ZipArchive::new(file).unwrap();
    let mut names = Vec::new();
    for i in 0..archive.len() {
        let entry = archive.by_index(i).unwrap();
        names.push(entry.name().unwrap().to_string());
        assert_eq!(entry.compression(), zip::CompressionMethod::Deflated, "{}", names.last().unwrap());
    }
    names.sort();
    let mut expected: Vec<String> = [
        "RE4x SD Enhance.exe",
        "nsh/app.json",
        "nsh/bundle.nshc",
        "nsh/assets/note.txt",
        "tools/ffmpeg.exe",
        "tools/realesrgan-ncnn-vulkan.exe",
        "tools/vcomp140.dll",
        "tools/models/a.bin",
        "tools/models/b.param",
        "README.md",
        "LICENSE",
        "RELEASE_INFO.txt",
        "CHANGELOG.md",
    ]
    .into_iter()
    .map(|rel| format!("{top}/{rel}"))
    .collect();
    expected.sort();
    assert_eq!(names, expected);
    assert!(stdout.contains("13 个文件条目"), "{stdout}");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn package_passes_runner_profile_env_only_to_the_nsh_package() {
    let root = temp_root("runner-env");
    make_fake_project(&root);
    let fake = root.join("fake-nsh.cmd");
    let log = root.join("fake-nsh.log");
    // A fake NSH records the runner-profile environment it received and fails,
    // so `xtask package` stops before assembly. CRLF is required for .cmd files.
    fs::write(
        &fake,
        ["@echo off",
         "echo PANIC=%CARGO_PROFILE_RUNNER_PANIC%>\"%~dp0fake-nsh.log\"",
         "echo OPT=%CARGO_PROFILE_RUNNER_OPT_LEVEL%>>\"%~dp0fake-nsh.log\"",
         "echo ARGS=%*>>\"%~dp0fake-nsh.log\"",
         "exit /b 1",
         ""]
        .join("\r\n"),
    )
    .unwrap();

    // check/test run NSH without the runner-profile overrides.
    let check = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("--root")
        .arg(&root)
        .arg("check")
        .env("NSH", &fake)
        .output()
        .expect("run xtask check");
    assert!(!check.status.success(), "the fake nsh exits 1");
    let logged = fs::read_to_string(&log).unwrap_or_default();
    assert!(logged.contains("ARGS=check app"), "{logged}");
    assert!(!logged.contains("PANIC=abort"), "check must not get the release profile: {logged}");
    assert!(!logged.contains("OPT=z"), "check must not get the release profile: {logged}");
    fs::remove_file(&log).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("--root")
        .arg(&root)
        .arg("package")
        .env("NSH", &fake)
        .output()
        .expect("run xtask package");
    assert!(!out.status.success(), "the fake nsh exits 1, so packaging must fail");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let logged = fs::read_to_string(&log).unwrap_or_default();
    assert!(logged.contains("PANIC=abort"), "{logged}\n{stdout}");
    assert!(logged.contains("OPT=z"), "{logged}\n{stdout}");
    assert!(logged.contains("ARGS=package app --target windows --out"), "{logged}");
    assert!(stdout.contains("CARGO_PROFILE_RUNNER_PANIC=abort"), "{stdout}");
    assert!(stdout.contains("CARGO_PROFILE_RUNNER_OPT_LEVEL=z"), "{stdout}");
    let _ = fs::remove_dir_all(&root);

    // --skip-build never starts NSH, so it must not consult the fake one.
    let root = temp_root("runner-env-skip");
    make_fake_project(&root);
    let fake = root.join("fake-nsh.cmd");
    let log = root.join("fake-nsh.log");
    fs::write(&fake, "@echo off\r\necho invoked>\"%~dp0fake-nsh.log\"\r\nexit /b 1\r\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("--root")
        .arg(&root)
        .args(["package", "--skip-build"])
        .env("NSH", &fake)
        .output()
        .expect("run xtask package --skip-build");
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!log.exists(), "--skip-build must not invoke NSH");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn package_refuses_tampered_or_missing_tools() {
    // Tampered tool: PLAB baseline says ffmpeg.exe is something else.
    let root = temp_root("tampered");
    let baseline = make_fake_project(&root);
    let good_hash = sha256_hex(b"ffmpeg bytes");
    let bad_hash = "0".repeat(64);
    fs::write(
        root.join("PLAN").join("tools-baseline.sha256"),
        baseline.replace(&good_hash, &bad_hash),
    )
    .unwrap();
    let out = run(&root, &["package", "--skip-build"]);
    assert!(!out.status.success(), "tampered tools must fail packaging");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("不一致") || stderr.contains("缺少基线文件"), "{stderr}");
    assert!(!root.join("release").join("RE4x-SD-Enhance-v3.0.0").exists());
    let _ = fs::remove_dir_all(&root);

    // Missing tool file.
    let root = temp_root("missing-tool");
    make_fake_project(&root);
    fs::remove_file(root.join("tools").join("vcomp140.dll")).unwrap();
    let out = run(&root, &["package", "--skip-build"]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("缺少基线文件"), "{stderr}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn package_skip_build_without_nsh_output_fails_with_hint() {
    let root = temp_root("no-out");
    fs::create_dir_all(root.join("app")).unwrap();
    fs::write(
        root.join("app").join("nsh.json"),
        "{\n  \"name\": \"RE4x SD Enhance\",\n  \"version\": \"3.0.0\",\n  \"build\": 1\n}\n",
    )
    .unwrap();
    let out = run(&root, &["package", "--skip-build"]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("NSH 输出目录"), "{stderr}");
    assert!(stderr.contains("--skip-build"), "{stderr}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn unknown_subcommand_and_bad_package_flag_fail() {
    let root = temp_root("bad-cmd");
    fs::create_dir_all(root.join("app")).unwrap();
    fs::write(
        root.join("app").join("nsh.json"),
        "{\n  \"name\": \"RE4x SD Enhance\",\n  \"version\": \"3.0.0\",\n  \"build\": 1\n}\n",
    )
    .unwrap();
    let out = run(&root, &["nope"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("未知子命令"));
    let out = run(&root, &["package", "--wat"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("未知的 package 参数"));
    let out = run(&root, &["package", "--extreme", "--skip-build"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("不能与 --skip-build 同用"));
    let out = run(&root, &["package", "--upx"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("需要一个 upx.exe 路径"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn smoke_extracts_release_and_cleans_up_on_unlaunchable_exe() {
    let root = temp_root("smoke");
    make_fake_project(&root);
    ok(&root, &["package", "--skip-build"]);

    let count_smoke_dirs = || -> usize {
        fs::read_dir(std::env::temp_dir())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(&format!("re4x-smoke-{}-", std::process::id())))
            .count()
    };
    let before = count_smoke_dirs();

    // The fake exe is not a valid Windows executable: extraction must succeed,
    // launching must fail, the command must fail, and the temp dir is removed.
    let out = run(&root, &["smoke", "--wait", "1"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "a non-executable must not pass smoke");
    assert!(stdout.contains("已解压 13 个文件"), "{stdout}");
    assert!(stdout.contains("RE4x-SD-Enhance-v3.0.0/"), "{stdout}");
    assert!(stderr.contains("无法启动"), "{stderr}");
    assert_eq!(count_smoke_dirs(), before, "temp extraction dir must be cleaned without --keep");

    // --keep leaves the extracted tree behind so it can be inspected.
    let out = run(&root, &["smoke", "--wait", "1", "--keep"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success());
    let line = stdout
        .lines()
        .find_map(|l| l.strip_prefix("[smoke] 保留解压目录:"))
        .unwrap_or_else(|| panic!("no keep line in stdout: {stdout}"))
        .trim();
    let kept = PathBuf::from(line);
    assert!(kept.is_dir(), "kept dir {} should exist", kept.display());
    assert!(kept.join("RE4x-SD-Enhance-v3.0.0").join("RE4x SD Enhance.exe").is_file());
    assert!(kept.join("RE4x-SD-Enhance-v3.0.0").join("tools").join("models").join("a.bin").is_file());
    fs::remove_dir_all(&kept).unwrap();
    let _ = fs::remove_dir_all(&root);
}

// Keep the unused-import warning away when only some tests are compiled on a
// platform: this helper writes files for ad-hoc debugging if needed.
#[allow(dead_code)]
fn write_text(path: &Path, text: &str) {
    let mut f = File::create(path).unwrap();
    f.write_all(text.as_bytes()).unwrap();
}
