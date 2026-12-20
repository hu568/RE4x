//! CLI-level tests for xtask: version editing, Windows/Linux release assembly,
//! target baseline selection and clean-extraction smoke do not need NSH or the
//! real app. check/test are exercised against the real toolchain manually.

use std::fs::{self, File};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256};
use tar::Archive as TarArchive;
use zip::ZipArchive;

const ARCH: &str = std::env::consts::ARCH;

fn temp_root(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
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

const APP_NAME: &str = "RE4x SD Enhance";
const APP_VERSION: &str = "3.1.0";
// Real NSH 0.10.1 Linux package executable name: the app name with all
// whitespace removed (directory/display name keep the spaces).
const LINUX_MAIN: &str = "RE4xSDEnhance";
fn windows_top() -> String {
    format!("RE4x-SD-Enhance-v{APP_VERSION}-windows-{ARCH}")
}
fn linux_top() -> String {
    format!("RE4x-SD-Enhance-v{APP_VERSION}-linux-{ARCH}")
}

const LINUX_EXE_BYTES: &[u8] = b"not a real linux executable";
const LINUX_FFMPEG_BYTES: &[u8] = b"linux ffmpeg bytes";

const BASELINE_FIXTURE: [(&str, &[u8]); 6] = [
    ("ffmpeg.exe", b"ffmpeg bytes"),
    ("realesrgan-ncnn-vulkan.exe", b"engine bytes"),
    ("vcomp140.dll", b"dll bytes"),
    ("linux/ffmpeg", b"linux ffmpeg bytes"),
    ("models/a.bin", b"model a"),
    ("models/b.param", b"param b"),
];

/// Lay out a fake repository root: app/nsh.json (3.1.0), prebuilt Windows and
/// Linux NSH outputs, fake tools for both targets plus legacy Windows engine /
/// DLL entries in the baseline, shared models, and the docs. Returns the baseline
/// text. Every test only ever mutates this temporary root.
fn make_fake_project(root: &Path) -> String {
    fs::create_dir_all(root.join("app")).unwrap();
    fs::write(
        root.join("app").join("nsh.json"),
        "{\n  \"name\": \"RE4x SD Enhance\",\n  \"id\": \"com.hu568.re4x\",\n  \"version\": \"3.1.0\",\n  \"build\": 2\n}\n",
    )
    .unwrap();

    // Windows NSH output: <out>/<Name>.exe + nsh/ (+ dxcompiler and NSH's own slim zip).
    let win_out = root.join("release").join(".nsh-out");
    let win_pkg = win_out.join(APP_NAME);
    fs::create_dir_all(win_pkg.join("nsh").join("assets")).unwrap();
    fs::write(win_pkg.join(format!("{APP_NAME}.exe")), b"MZ fake exe").unwrap();
    fs::write(
        win_pkg.join("nsh").join("app.json"),
        "{\"version\":\"3.1.0\"}",
    )
    .unwrap();
    fs::write(win_pkg.join("nsh").join("bundle.nshc"), b"bytecode").unwrap();
    fs::write(
        win_pkg.join("nsh").join("assets").join("note.txt"),
        b"asset",
    )
    .unwrap();
    // NSH Windows always ships the DirectX shader compiler for a runner that
    // links its shader feature; RE4x mounts no Shader, so packaging drops these.
    fs::write(win_pkg.join("dxcompiler.dll"), b"fake dxcompiler").unwrap();
    for name in [
        "dxcompiler.LICENSE-LLVM.txt",
        "dxcompiler.LICENSE-MIT.txt",
        "dxcompiler.LICENSE-MS.txt",
    ] {
        fs::write(win_pkg.join(name), b"license").unwrap();
    }
    fs::write(win_out.join(format!("{APP_NAME}.zip")), b"nsh slim zip").unwrap();

    // Linux NSH 0.10.1 output (measured shape): <out>/<Name>/ directory keeps the
    // display name with spaces, but its executable is RE4xSDEnhance (whitespace
    // stripped), with nsh/, .desktop, .metainfo.xml, .png and NSH's own
    // <Name>.tar.gz beside the directory.
    let linux_out = root.join("release").join(".nsh-out-linux");
    let linux_pkg = linux_out.join(APP_NAME);
    fs::create_dir_all(linux_pkg.join("nsh").join("assets")).unwrap();
    fs::write(linux_pkg.join(LINUX_MAIN), LINUX_EXE_BYTES).unwrap();
    fs::write(
        linux_pkg.join("nsh").join("app.json"),
        "{\"version\":\"3.1.0\"}",
    )
    .unwrap();
    fs::write(linux_pkg.join("nsh").join("bundle.nshc"), b"bytecode").unwrap();
    fs::write(
        linux_pkg.join("nsh").join("assets").join("note.txt"),
        b"asset",
    )
    .unwrap();
    fs::write(
        linux_pkg.join("com.hu568.re4x.desktop"),
        format!("[Desktop Entry]\nType=Application\nName={APP_NAME}\nExec={LINUX_MAIN}\nStartupWMClass=com.hu568.re4x\n"),
    )
    .unwrap();
    fs::write(
        linux_pkg.join("com.hu568.re4x.metainfo.xml"),
        "<component type=\"desktop-application\"><id>com.hu568.re4x</id></component>\n",
    )
    .unwrap();
    fs::write(linux_pkg.join("com.hu568.re4x.png"), b"fake png").unwrap();
    fs::write(
        linux_out.join(format!("{APP_NAME}.tar.gz")),
        b"nsh linux slim archive",
    )
    .unwrap();

    let tools = root.join("tools");
    let mut baseline = String::new();
    for (rel, bytes) in BASELINE_FIXTURE {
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
    fs::write(root.join("RELEASE_INFO.txt"), "v3.1.0 layout").unwrap();
    fs::write(root.join("CHANGELOG.md"), "log").unwrap();
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs").join("usage.md"), "# Usage\n").unwrap();
    baseline
}

fn tree_files(dir: &Path, prefix: &str) -> Vec<String> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let path = entry.path();
        if path.is_dir() {
            out.extend(tree_files(&path, &rel));
        } else if path.is_file() {
            out.push(rel);
        }
    }
    out.sort();
    out
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn copy_dir_all(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_all(&from, &to);
        } else if from.is_file() {
            fs::copy(&from, &to).unwrap();
        }
    }
}

fn read_targz_entries(path: &Path) -> Vec<(String, Vec<u8>, u32)> {
    let file = File::open(path).unwrap();
    let decoder = GzDecoder::new(file);
    let mut archive = TarArchive::new(decoder);
    let mut out = Vec::new();
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let name = String::from_utf8(entry.path_bytes().to_vec()).expect("tar entry name is UTF-8");
        assert!(
            entry.header().entry_type().is_file(),
            "{} should be a regular file",
            name
        );
        let mode = entry.header().mode().unwrap();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        out.push((name, data, mode));
    }
    out
}

fn write_octal(field: &mut [u8], value: u64) {
    let s = format!("{:0width$o}\0", value, width = field.len() - 1);
    field.copy_from_slice(s.as_bytes());
}

/// Write a raw ustar archive, deliberately without sanitising entry names, so
/// tests can feed traversal names to the extractor (tar::Builder refuses them).
fn write_tar_gz(path: &Path, entries: &[(&str, &[u8])]) {
    let file = File::create(path).unwrap();
    let mut encoder = GzEncoder::new(file, Compression::default());
    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        assert!(
            name_bytes.len() < 100,
            "raw test tar name fits ustar name field"
        );
        let mut header = [0u8; 512];
        header[..name_bytes.len()].copy_from_slice(name_bytes);
        write_octal(&mut header[100..108], 0o644);
        write_octal(&mut header[108..116], 0);
        write_octal(&mut header[116..124], 0);
        write_octal(&mut header[124..136], data.len() as u64);
        write_octal(&mut header[136..148], 0);
        header[148..156].fill(b' ');
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let sum: u32 = header.iter().map(|&b| b as u32).sum();
        let checksum = format!("{sum:06o}\0 ");
        header[148..156].copy_from_slice(checksum.as_bytes());
        encoder.write_all(&header).unwrap();
        encoder.write_all(data).unwrap();
        let pad = (512 - data.len() % 512) % 512;
        encoder.write_all(&vec![0u8; pad]).unwrap();
    }
    encoder.write_all(&[0u8; 1024]).unwrap();
    encoder.finish().unwrap();
}

fn count_smoke_dirs() -> usize {
    fs::read_dir(std::env::temp_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(&format!("re4x-smoke-{}-", std::process::id()))
        })
        .count()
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
fn package_skip_build_assembles_windows_release_and_zip() {
    let root = temp_root("package-win");
    make_fake_project(&root);

    let stdout = ok(&root, &["package", "--target", "windows", "--skip-build"]);
    assert!(stdout.contains("校验通过"), "{stdout}");
    assert!(stdout.contains("sha256"), "{stdout}");
    assert!(stdout.contains("target windows"), "{stdout}");
    assert!(stdout.contains("只校验/收集自身 tools 条目"), "{stdout}");

    let top = windows_top();
    let stage = root.join("release").join(&top);
    assert!(stage.join(format!("{APP_NAME}.exe")).is_file());
    assert!(
        !stage.join(format!("{APP_NAME}.zip")).exists(),
        "NSH's own Windows zip must not be part of the release"
    );
    assert!(
        !stage.join("dxcompiler.dll").exists(),
        "the unused shader compiler must not be shipped"
    );
    for name in [
        "dxcompiler.LICENSE-LLVM.txt",
        "dxcompiler.LICENSE-MIT.txt",
        "dxcompiler.LICENSE-MS.txt",
    ] {
        assert!(!stage.join(name).exists(), "{name} must not be shipped");
    }
    // NSH's own output is left intact: only the assembled release drops these.
    assert!(
        root.join("release")
            .join(".nsh-out")
            .join(APP_NAME)
            .join("dxcompiler.dll")
            .is_file()
    );
    assert!(
        stdout.contains("剔除本应用不用的 NSH 运行时文件: dxcompiler.dll"),
        "{stdout}"
    );
    assert_eq!(
        fs::read(stage.join("tools").join("ffmpeg.exe")).unwrap(),
        b"ffmpeg bytes"
    );
    assert_eq!(
        fs::read(stage.join("tools").join("models").join("b.param")).unwrap(),
        b"param b"
    );
    // Filter-only Windows manifest: no standalone engine, vcomp140 or Linux tool.
    assert!(
        !stage
            .join("tools")
            .join("realesrgan-ncnn-vulkan.exe")
            .exists()
    );
    assert!(!stage.join("tools").join("vcomp140.dll").exists());
    assert!(!stage.join("tools").join("ffmpeg").exists());
    assert!(!stage.join("tools").join("linux").exists());
    for doc in ["README.md", "LICENSE", "RELEASE_INFO.txt", "CHANGELOG.md"] {
        assert!(stage.join(doc).is_file(), "missing doc {doc}");
    }
    assert_eq!(
        fs::read_to_string(stage.join("docs/usage.md")).unwrap(),
        "# Usage\n"
    );

    let zip_path = root.join("release").join(format!("{top}.zip"));
    let file = File::open(&zip_path).unwrap();
    let mut archive = ZipArchive::new(file).unwrap();
    let mut names = Vec::new();
    for i in 0..archive.len() {
        let entry = archive.by_index(i).unwrap();
        names.push(entry.name().unwrap().to_string());
        assert_eq!(
            entry.compression(),
            zip::CompressionMethod::Deflated,
            "{}",
            names.last().unwrap()
        );
    }
    names.sort();
    let mut expected: Vec<String> = [
        "RE4x SD Enhance.exe",
        "nsh/app.json",
        "nsh/bundle.nshc",
        "nsh/assets/note.txt",
        "tools/ffmpeg.exe",
        "tools/models/a.bin",
        "tools/models/b.param",
        "README.md",
        "docs/usage.md",
        "LICENSE",
        "RELEASE_INFO.txt",
        "CHANGELOG.md",
    ]
    .into_iter()
    .map(|rel| format!("{top}/{rel}"))
    .collect();
    expected.sort();
    assert_eq!(names, expected);
    assert!(
        !names.iter().any(|n| n.contains("realesrgan")
            || n.contains("vcomp140")
            || n.contains("linux")
            || n.ends_with("/tools/ffmpeg")),
        "{names:?}"
    );
    assert!(stdout.contains("12 个文件条目"), "{stdout}");
    // The Linux archive path and historical v3.0.0 Windows paths must not be side-produced.
    assert!(
        !root
            .join("release")
            .join(format!("{}.tar.gz", linux_top()))
            .exists()
    );
    assert!(!root.join("release").join("RE4x-SD-Enhance-v3.0.0").exists());
    assert!(
        !root
            .join("release")
            .join("RE4x-SD-Enhance-v3.0.0.zip")
            .exists()
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn package_linux_target_assembles_targz_without_windows_binaries() {
    let root = temp_root("package-linux");
    make_fake_project(&root);

    let stdout = ok(&root, &["package", "--target", "linux", "--skip-build"]);
    assert!(stdout.contains("校验通过"), "{stdout}");
    assert!(stdout.contains("target linux"), "{stdout}");
    assert!(stdout.contains("只校验/收集自身 tools 条目"), "{stdout}");
    assert!(stdout.contains("[tar.gz] 校验通过"), "{stdout}");
    assert!(stdout.contains("15 个文件条目"), "{stdout}");

    let top = linux_top();
    let stage = root.join("release").join(&top);
    let tar_gz = root.join("release").join(format!("{top}.tar.gz"));
    assert!(stage.is_dir(), "Linux stage dir should exist");
    assert!(tar_gz.is_file(), "Linux tar.gz should exist");
    // The output directory/display name keeps spaces; the executable keeps its
    // real NSH whitespace-stripped name (never renamed by xtask).
    assert!(stage.join(LINUX_MAIN).is_file());
    assert_eq!(fs::read(stage.join(LINUX_MAIN)).unwrap(), LINUX_EXE_BYTES);
    assert!(
        !stage.join(APP_NAME).exists(),
        "legacy spaced executable must not replace NSH's RE4xSDEnhance"
    );
    assert!(stage.join("com.hu568.re4x.metainfo.xml").is_file());
    assert_eq!(
        fs::read(stage.join("tools").join("ffmpeg")).unwrap(),
        LINUX_FFMPEG_BYTES
    );
    assert!(stage.join("tools").join("models").join("a.bin").is_file());
    assert!(stage.join("com.hu568.re4x.desktop").is_file());
    assert!(stage.join("com.hu568.re4x.png").is_file());
    assert!(
        std::fs::read_to_string(stage.join("com.hu568.re4x.desktop"))
            .unwrap()
            .contains("Exec=RE4xSDEnhance")
    );
    assert!(stage.join("nsh").join("app.json").is_file());
    // Linux release never carries Windows binaries or the Windows-only staged layout.
    assert!(!stage.join("tools").join("ffmpeg.exe").exists());
    assert!(
        !stage
            .join("tools")
            .join("realesrgan-ncnn-vulkan.exe")
            .exists()
    );
    assert!(!stage.join("tools").join("vcomp140.dll").exists());
    assert!(!stage.join("tools").join("linux").exists());
    assert!(!stage.join("dxcompiler.dll").exists());
    let staged_files = tree_files(&stage, "");
    for rel in &staged_files {
        let lower = rel.to_ascii_lowercase();
        assert!(
            !lower.ends_with(".exe"),
            "Linux release must not contain .exe: {rel}"
        );
        assert!(
            !lower.ends_with(".dll"),
            "Linux release must not contain .dll: {rel}"
        );
        assert!(
            !lower.starts_with("tools/linux/"),
            "Linux release must not retain staged path: {rel}"
        );
    }
    assert!(
        !staged_files
            .iter()
            .any(|f| f.contains("realesrgan") || f.contains("vcomp140")),
        "{staged_files:?}"
    );
    // NSH's own Linux tar.gz stays untouched in its output directory and is not copied.
    assert!(
        root.join("release")
            .join(".nsh-out-linux")
            .join(format!("{APP_NAME}.tar.gz"))
            .is_file()
    );
    assert!(!stage.join(format!("{APP_NAME}.tar.gz")).exists());

    let entries = read_targz_entries(&tar_gz);
    let names: Vec<String> = entries.iter().map(|(n, _, _)| n.clone()).collect();
    let mut expected = [
        "RE4xSDEnhance",
        "nsh/app.json",
        "nsh/bundle.nshc",
        "nsh/assets/note.txt",
        "com.hu568.re4x.desktop",
        "com.hu568.re4x.metainfo.xml",
        "com.hu568.re4x.png",
        "tools/ffmpeg",
        "tools/models/a.bin",
        "tools/models/b.param",
        "README.md",
        "docs/usage.md",
        "LICENSE",
        "RELEASE_INFO.txt",
        "CHANGELOG.md",
    ]
    .into_iter()
    .map(|rel| format!("{top}/{rel}"))
    .collect::<Vec<_>>();
    expected.sort();
    let mut got_sorted = names.clone();
    got_sorted.sort();
    assert_eq!(
        got_sorted, expected,
        "tar.gz entries must match stage; got {names:?}"
    );
    for name in &names {
        assert!(name.starts_with(&format!("{top}/")), "{name}");
        assert!(
            !name.contains('\\'),
            "tar entry must use forward slashes: {name}"
        );
        assert!(!name.ends_with(".exe") && !name.ends_with(".dll"), "{name}");
    }
    for (name, data, mode) in &entries {
        let rel = name.strip_prefix(&format!("{top}/")).unwrap();
        let stage_data = fs::read(stage.join(rel)).unwrap();
        assert_eq!(data, &stage_data, "tar content mismatch for {rel}");
        if rel == LINUX_MAIN || rel == "tools/ffmpeg" {
            assert_ne!(
                mode & 0o111,
                0,
                "{rel} must be executable in tar.gz, mode={mode:o}"
            );
        } else if rel == "README.md" {
            assert_eq!(
                mode & 0o111,
                0,
                "README.md should not be executable, mode={mode:o}"
            );
        }
    }

    // Windows and Linux releases of the same version coexist; packaging Windows
    // afterwards must not remove or rewrite the Linux stage/archive.
    let linux_tar_before = fs::read(&tar_gz).unwrap();
    let win_stdout = ok(&root, &["package", "--target", "windows", "--skip-build"]);
    assert!(win_stdout.contains("12 个文件条目"), "{win_stdout}");
    assert!(stage.is_dir());
    assert!(tar_gz.is_file());
    assert_eq!(
        fs::read(&tar_gz).unwrap(),
        linux_tar_before,
        "Windows packaging must not touch Linux archive"
    );
    assert!(root.join("release").join(windows_top()).is_dir());
    assert!(
        root.join("release")
            .join(format!("{}.zip", windows_top()))
            .is_file()
    );
    let win_names: Vec<String> = {
        let file = File::open(root.join("release").join(format!("{}.zip", windows_top()))).unwrap();
        let mut archive = ZipArchive::new(file).unwrap();
        (0..archive.len())
            .map(|i| archive.by_index(i).unwrap().name().unwrap().to_string())
            .collect()
    };
    assert!(
        !win_names
            .iter()
            .any(|n| n.contains("linux") || n.ends_with("/tools/ffmpeg")),
        "{win_names:?}"
    );

    let _ = fs::remove_dir_all(&root);
}

/// WSL DrvFS reports 0777 for every staged file. The tar.gz must not inherit
/// that: normalize the release-root main program and tools/ffmpeg to exactly
/// 0755 and every other regular file (docs, nsh/, models, .desktop) to exactly
/// 0644, regardless of the staged bits.
#[cfg(unix)]
#[test]
fn package_linux_normalizes_tar_modes_from_drvfs_0777_stage() {
    use std::os::unix::fs::PermissionsExt;

    let root = temp_root("linux-mode-0777");
    make_fake_project(&root);

    let set_777 = |p: &Path| {
        if p.is_file() {
            fs::set_permissions(p, fs::Permissions::from_mode(0o777)).unwrap();
        }
    };

    // Linux NSH output files (fs::copy preserves the source mode, so the stage
    // inherits 0777 exactly like a WSL DrvFS checkout).
    let pkg = root.join("release").join(".nsh-out-linux").join(APP_NAME);
    for rel in [
        LINUX_MAIN,
        "nsh/app.json",
        "nsh/bundle.nshc",
        "nsh/assets/note.txt",
        "com.hu568.re4x.desktop",
        "com.hu568.re4x.metainfo.xml",
        "com.hu568.re4x.png",
    ] {
        set_777(&pkg.join(rel));
    }
    // Runtime tools (models + Linux ffmpeg) and the repo-root docs.
    let tools = root.join("tools");
    for rel in ["linux/ffmpeg", "models/a.bin", "models/b.param"] {
        set_777(&tools.join(rel));
    }
    for name in ["README.md", "LICENSE", "RELEASE_INFO.txt", "CHANGELOG.md"] {
        set_777(&root.join(name));
    }
    set_777(&root.join("docs").join("usage.md"));

    let stdout = ok(&root, &["package", "--target", "linux", "--skip-build"]);
    assert!(stdout.contains("[tar.gz] 校验通过"), "{stdout}");

    let top = linux_top();
    let stage = root.join("release").join(&top);
    // Prove the staged inputs really are 0777 before the archive normalizes them.
    let staged_readme_mode = fs::metadata(stage.join("README.md"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        staged_readme_mode, 0o777,
        "fixture must stage 0777 (DrvFS-like), got mode={staged_readme_mode:o}"
    );

    let tar_gz = root.join("release").join(format!("{top}.tar.gz"));
    let entries = read_targz_entries(&tar_gz);
    assert!(!entries.is_empty(), "tar.gz should contain entries");
    for (name, _data, mode) in &entries {
        let rel = name
            .strip_prefix(&format!("{top}/"))
            .unwrap_or_else(|| panic!("entry outside top dir: {name}"));
        let m = mode & 0o777;
        if rel == LINUX_MAIN || rel == "tools/ffmpeg" {
            assert_eq!(m, 0o755, "{rel} must be exactly 0755 in tar.gz, mode={m:o}");
        } else {
            assert_eq!(
                m, 0o644,
                "{rel} must be exactly 0644 (no DrvFS 0777 leak), mode={m:o}"
            );
        }
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn default_target_follows_host() {
    let root = temp_root("default-target");
    make_fake_project(&root);
    let out = ok(&root, &["package", "--skip-build"]);
    let release = root.join("release");
    if cfg!(windows) {
        assert!(
            release.join(format!("{}.zip", windows_top())).is_file(),
            "{out}"
        );
        assert!(!release.join(format!("{}.tar.gz", linux_top())).exists());
        assert!(out.contains("target windows"), "{out}");
    } else if cfg!(target_os = "linux") {
        assert!(
            release.join(format!("{}.tar.gz", linux_top())).is_file(),
            "{out}"
        );
        assert!(!release.join(format!("{}.zip", windows_top())).exists());
        assert!(out.contains("target linux"), "{out}");
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn targets_verify_only_their_own_tools() {
    // Missing Linux staged tool: Windows still packages; Linux fails at source verification.
    let root = temp_root("target-tools-a");
    make_fake_project(&root);
    let linux_ffmpeg = root.join("tools").join("linux").join("ffmpeg");
    fs::remove_file(&linux_ffmpeg).unwrap();
    let win_out = ok(&root, &["package", "--target", "windows", "--skip-build"]);
    assert!(win_out.contains("target windows"), "{win_out}");
    let out = run(&root, &["package", "--target", "linux", "--skip-build"]);
    assert!(
        !out.status.success(),
        "missing Linux ffmpeg must fail Linux packaging"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("[source] 缺少基线文件") && stderr.contains("linux/ffmpeg"),
        "{stderr}"
    );
    assert!(!root.join("release").join(linux_top()).exists());
    let _ = fs::remove_dir_all(&root);

    // Missing Windows tool: Linux still packages; Windows fails at source verification.
    let root = temp_root("target-tools-b");
    make_fake_project(&root);
    fs::remove_file(root.join("tools").join("ffmpeg.exe")).unwrap();
    let linux_out = ok(&root, &["package", "--target", "linux", "--skip-build"]);
    assert!(linux_out.contains("target linux"), "{linux_out}");
    let out = run(&root, &["package", "--target", "windows", "--skip-build"]);
    assert!(
        !out.status.success(),
        "missing Windows ffmpeg must fail Windows packaging"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("[source] 缺少基线文件") && stderr.contains("ffmpeg.exe"),
        "{stderr}"
    );
    assert!(!root.join("release").join(windows_top()).exists());
    let _ = fs::remove_dir_all(&root);

    // Linux baseline entry absent: Linux reports the missing baseline entry; Windows still passes.
    let root = temp_root("target-baseline");
    let baseline = make_fake_project(&root);
    let filtered: String = baseline
        .lines()
        .filter(|l| !l.contains("linux\\ffmpeg"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(
        root.join("PLAN").join("tools-baseline.sha256"),
        format!("{filtered}\n"),
    )
    .unwrap();
    let win_out = ok(&root, &["package", "--target", "windows", "--skip-build"]);
    assert!(win_out.contains("target windows"), "{win_out}");
    let out = run(&root, &["package", "--target", "linux", "--skip-build"]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("tools 基线缺少 linux 目标") && stderr.contains("tools/linux/ffmpeg"),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn package_linux_refuses_tampered_tool_and_windows_binary_in_output() {
    // Tampered Linux ffmpeg: Linux refuses; Windows ignores the ling entry and still passes.
    let root = temp_root("linux-tamper");
    make_fake_project(&root);
    fs::write(
        root.join("tools").join("linux").join("ffmpeg"),
        b"tampered linux ffmpeg",
    )
    .unwrap();
    let win_out = ok(&root, &["package", "--target", "windows", "--skip-build"]);
    assert!(win_out.contains("target windows"), "{win_out}");
    let out = run(&root, &["package", "--target", "linux", "--skip-build"]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("[source] 文件与基线不一致") && stderr.contains("linux/ffmpeg"),
        "{stderr}"
    );
    assert!(!root.join("release").join(linux_top()).exists());
    let _ = fs::remove_dir_all(&root);

    // An unexpected .exe in the Linux NSH output must be rejected before archiving.
    let root = temp_root("linux-dot-exe");
    make_fake_project(&root);
    fs::write(
        root.join("release")
            .join(".nsh-out-linux")
            .join(APP_NAME)
            .join("helper.exe"),
        b"MZ stray",
    )
    .unwrap();
    let out = run(&root, &["package", "--target", "linux", "--skip-build"]);
    assert!(
        !out.status.success(),
        "Linux release with stray .exe must fail"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Linux 发行目录不允许包含 Windows 二进制") && stderr.contains("helper.exe"),
        "{stderr}"
    );
    assert!(
        !root
            .join("release")
            .join(format!("{}.tar.gz", linux_top()))
            .exists()
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn package_linux_does_not_use_windows_nsh_output() {
    let root = temp_root("linux-locator");
    make_fake_project(&root);
    fs::remove_dir_all(root.join("release").join(".nsh-out-linux")).unwrap();
    let out = run(&root, &["package", "--target", "linux", "--skip-build"]);
    assert!(
        !out.status.success(),
        "Linux packaging must not fall back to Windows .exe output"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("NSH 输出目录")
            && stderr.contains(".nsh-out-linux")
            && stderr.contains("--skip-build"),
        "{stderr}"
    );
    assert!(!root.join("release").join(linux_top()).exists());
    assert!(
        root.join("release")
            .join(".nsh-out")
            .join(APP_NAME)
            .join(format!("{APP_NAME}.exe"))
            .is_file()
    );
    let _ = fs::remove_dir_all(&root);

    // Conversely a Linux-shaped output is not a Windows package directory.
    let root = temp_root("win-locator");
    fs::create_dir_all(root.join("app")).unwrap();
    fs::write(
        root.join("app").join("nsh.json"),
        "{\n  \"name\": \"RE4x SD Enhance\",\n  \"version\": \"3.1.0\",\n  \"build\": 2\n}\n",
    )
    .unwrap();
    let linux_only = root.join("release").join(".nsh-out").join(APP_NAME);
    fs::create_dir_all(linux_only.join("nsh")).unwrap();
    fs::write(linux_only.join(LINUX_MAIN), b"no exe here").unwrap();
    fs::write(root.join("README.md"), "readme").unwrap();
    fs::write(root.join("LICENSE"), "gpl").unwrap();
    fs::write(root.join("RELEASE_INFO.txt"), "v3.1.0").unwrap();
    let out = run(&root, &["package", "--target", "windows", "--skip-build"]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("没有找到 windows 的 NSH 应用目录"),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn package_passes_runner_profile_env_only_to_windows_nsh_package() {
    let root = temp_root("runner-env");
    make_fake_project(&root);
    let fake = root.join("fake-nsh.cmd");
    let log = root.join("fake-nsh.log");
    // A fake NSH records the runner-profile environment it received and fails,
    // so xtask package stops before assembly. CRLF is required for .cmd files.
    fs::write(
        &fake,
        [
            "@echo off",
            "echo PANIC=%CARGO_PROFILE_RUNNER_PANIC%>\"%~dp0fake-nsh.log\"",
            "echo OPT=%CARGO_PROFILE_RUNNER_OPT_LEVEL%>>\"%~dp0fake-nsh.log\"",
            "echo ARGS=%*>>\"%~dp0fake-nsh.log\"",
            "exit /b 1",
            "",
        ]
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
    assert!(
        !logged.contains("PANIC=abort"),
        "check must not get the release profile: {logged}"
    );
    assert!(
        !logged.contains("OPT=z"),
        "check must not get the release profile: {logged}"
    );
    fs::remove_file(&log).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("--root")
        .arg(&root)
        .arg("package")
        .args(["--target", "windows"])
        .env("NSH", &fake)
        .output()
        .expect("run xtask package");
    assert!(
        !out.status.success(),
        "the fake nsh exits 1, so packaging must fail"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let logged = fs::read_to_string(&log).unwrap_or_default();
    assert!(logged.contains("PANIC=abort"), "{logged}\n{stdout}");
    assert!(logged.contains("OPT=z"), "{logged}\n{stdout}");
    assert!(
        logged.contains("ARGS=package app --target windows --out"),
        "{logged}"
    );
    assert!(
        stdout.contains("CARGO_PROFILE_RUNNER_PANIC=abort"),
        "{stdout}"
    );
    assert!(
        stdout.contains("CARGO_PROFILE_RUNNER_OPT_LEVEL=z"),
        "{stdout}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[cfg(target_os = "linux")]
#[test]
fn package_linux_invokes_nsh_with_linux_target_and_no_windows_profile() {
    use std::os::unix::fs::PermissionsExt;
    let root = temp_root("runner-env-linux");
    make_fake_project(&root);
    let fake = root.join("fake-nsh.sh");
    let log = root.join("fake-nsh.log");
    fs::write(
        &fake,
        format!("#!/bin/sh\necho \"PANIC=$CARGO_PROFILE_RUNNER_PANIC\" > \"{}\"; echo \"OPT=$CARGO_PROFILE_RUNNER_OPT_LEVEL\" >> \"{}\"; echo \"ARGS=$*\" >> \"{}\"; exit 1\n", log.display(), log.display(), log.display()),
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("--root")
        .arg(&root)
        .args(["package", "--target", "linux"])
        .env("NSH", &fake)
        .output()
        .expect("run xtask package --target linux");
    assert!(!out.status.success(), "fake nsh exits 1");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let logged = fs::read_to_string(&log).unwrap_or_default();
    assert!(
        logged.contains("ARGS=package app --target linux --out"),
        "{logged}\n{stdout}"
    );
    assert!(
        logged.contains("PANIC=\n") || logged.contains("PANIC=\r\n"),
        "Linux package must not set Windows runner profile: {logged}"
    );
    assert!(
        logged.contains("OPT=\n") || logged.contains("OPT=\r\n"),
        "Linux package must not set Windows runner profile: {logged}"
    );
    assert!(
        !stdout.contains("CARGO_PROFILE_RUNNER_PANIC=abort"),
        "{stdout}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn package_skip_build_never_invokes_nsh() {
    let root = temp_root("runner-env-skip");
    make_fake_project(&root);
    let fake = root.join("fake-nsh-never");
    fs::write(&fake, "must not run").unwrap();
    // NSH points at a non-executable file: if --skip-build consulted it,
    // packaging would fail; success for either target proves it never did.
    let run_with_nsh = |args: &[&str]| -> Output {
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .arg("--root")
            .arg(&root)
            .args(args)
            .env("NSH", &fake)
            .output()
            .expect("run xtask")
    };
    for (target, expected) in [("windows", "target windows"), ("linux", "target linux")] {
        let out = run_with_nsh(&["package", "--target", target, "--skip-build"]);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "--skip-build {target} failed\n{stdout}\n{stderr}"
        );
        assert!(stdout.contains(expected), "{stdout}");
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn package_refuses_tampered_or_missing_tools() {
    // Tampered Windows tool: PLAN baseline says ffmpeg.exe is something else.
    let root = temp_root("tampered");
    let baseline = make_fake_project(&root);
    let good_hash = sha256_hex(b"ffmpeg bytes");
    let bad_hash = "0".repeat(64);
    fs::write(
        root.join("PLAN").join("tools-baseline.sha256"),
        baseline.replace(&good_hash, &bad_hash),
    )
    .unwrap();
    let out = run(&root, &["package", "--target", "windows", "--skip-build"]);
    assert!(!out.status.success(), "tampered tools must fail packaging");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("不一致") || stderr.contains("缺少基线文件"),
        "{stderr}"
    );
    assert!(!root.join("release").join(windows_top()).exists());
    let _ = fs::remove_dir_all(&root);

    // Missing Windows tool file.
    let root = temp_root("missing-tool");
    make_fake_project(&root);
    fs::remove_file(root.join("tools").join("ffmpeg.exe")).unwrap();
    let out = run(&root, &["package", "--target", "windows", "--skip-build"]);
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
        "{\n  \"name\": \"RE4x SD Enhance\",\n  \"version\": \"3.1.0\",\n  \"build\": 2\n}\n",
    )
    .unwrap();
    let out = run(&root, &["package", "--target", "windows", "--skip-build"]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("NSH 输出目录"), "{stderr}");
    assert!(stderr.contains("--skip-build"), "{stderr}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn unknown_subcommand_and_bad_flags_fail() {
    let root = temp_root("bad-cmd");
    make_fake_project(&root);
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
    let out = run(&root, &["package", "--target", "web", "--skip-build"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--target 仅支持 windows 或 linux"));
    let out = run(&root, &["package", "--target", "linux", "--extreme"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--extreme 仅支持 Windows"));
    let out = run(
        &root,
        &["package", "--target", "linux", "--upx", "some-upx"],
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--upx 仅支持 Windows"));
    let out = run(&root, &["package", "--target=linux", "--upx=some-upx"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--upx 仅支持 Windows"));
    let out = run(&root, &["smoke", "--target", "web"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--target 仅支持 windows 或 linux"));
    let out = run(&root, &["smoke", "--wat"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("未知的 smoke 参数"));
    #[cfg(not(target_os = "linux"))]
    {
        let out = run(&root, &["package", "--target", "linux"]);
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("Linux 包必须由 Linux 宿主"), "{stderr}");
        assert!(stderr.contains("--skip-build"), "{stderr}");
    }
    #[cfg(not(windows))]
    {
        let out = run(&root, &["package", "--target", "windows"]);
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("Windows 包必须由 Windows 宿主"), "{stderr}");
        assert!(stderr.contains("--skip-build"), "{stderr}");
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn smoke_extracts_windows_release_and_cleans_up_on_unlaunchable_exe() {
    let root = temp_root("smoke-win");
    make_fake_project(&root);
    ok(&root, &["package", "--target", "windows", "--skip-build"]);
    let top = windows_top();
    let before = count_smoke_dirs();

    // The fake exe is not a valid Windows executable. On any host launching it
    // must fail, the command must fail, and the temp dir must be removed.
    let out = run(&root, &["smoke", "--target", "windows", "--wait", "1"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "a non-executable must not pass smoke"
    );
    assert!(stdout.contains("已解压 zip 中的 12 个文件"), "{stdout}");
    assert!(stdout.contains(&format!("{top}/")), "{stdout}");
    assert!(
        stderr.contains("无法启动") || stderr.contains("提前退出"),
        "{stderr}"
    );
    assert_eq!(
        count_smoke_dirs(),
        before,
        "temp extraction dir must be cleaned without --keep"
    );

    // --keep leaves the extracted tree behind so it can be inspected.
    let out = run(
        &root,
        &["smoke", "--target", "windows", "--wait", "1", "--keep"],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success());
    let line = stdout
        .lines()
        .find_map(|l| l.strip_prefix("[smoke] 保留解压目录:"))
        .unwrap_or_else(|| panic!("no keep line in stdout: {stdout}"))
        .trim();
    let kept = PathBuf::from(line);
    assert!(kept.is_dir(), "kept dir {} should exist", kept.display());
    assert!(kept.join(&top).join(format!("{APP_NAME}.exe")).is_file());
    assert!(
        kept.join(&top)
            .join("tools")
            .join("models")
            .join("a.bin")
            .is_file()
    );
    assert!(
        !kept
            .join(&top)
            .join("tools")
            .join("realesrgan-ncnn-vulkan.exe")
            .exists()
    );
    fs::remove_dir_all(&kept).unwrap();
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn smoke_linux_targz_extracts_and_cleans_up_on_unlaunchable_exe() {
    let root = temp_root("smoke-linux");
    make_fake_project(&root);
    ok(&root, &["package", "--target", "linux", "--skip-build"]);
    let top = linux_top();
    let before = count_smoke_dirs();

    let out = run(&root, &["smoke", "--target", "linux", "--wait", "1"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "invalid Linux executable must not pass smoke"
    );
    assert!(stdout.contains("已解压 tar.gz 中的 15 个文件"), "{stdout}");
    assert!(stdout.contains(&format!("{top}/")), "{stdout}");
    assert!(stdout.contains("target linux"), "{stdout}");
    assert!(
        stderr.contains("无法启动") || stderr.contains("提前退出"),
        "{stderr}"
    );
    assert!(
        !stderr.contains("netstat"),
        "Linux smoke must not invoke netstat: {stderr}"
    );
    assert_eq!(
        count_smoke_dirs(),
        before,
        "temp extraction dir must be cleaned without --keep"
    );

    // Explicit --archive is the generic spelling for the Linux tar.gz (--zip stays accepted).
    let archive_rel = format!("release/{top}.tar.gz");
    let out = run(
        &root,
        &[
            "smoke",
            "--target",
            "linux",
            "--archive",
            &archive_rel,
            "--wait",
            "1",
            "--keep",
        ],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success());
    let line = stdout
        .lines()
        .find_map(|l| l.strip_prefix("[smoke] 保留解压目录:"))
        .unwrap_or_else(|| panic!("no keep line in stdout: {stdout}"))
        .trim();
    let kept = PathBuf::from(line);
    let extracted = kept.join(&top);
    assert!(
        extracted.join(LINUX_MAIN).is_file(),
        "Linux main program kept under its real NSH name"
    );
    assert_eq!(
        fs::read(extracted.join("tools").join("ffmpeg")).unwrap(),
        LINUX_FFMPEG_BYTES
    );
    assert!(
        extracted
            .join("tools")
            .join("models")
            .join("a.bin")
            .is_file()
    );
    assert!(extracted.join("com.hu568.re4x.desktop").is_file());
    assert!(!extracted.join("tools").join("ffmpeg.exe").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(extracted.join(LINUX_MAIN))
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(
            mode & 0o111,
            0,
            "extracted Linux executable must be executable, mode={mode:o}"
        );
        let tool_mode = fs::metadata(extracted.join("tools").join("ffmpeg"))
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(
            tool_mode & 0o111,
            0,
            "extracted tools/ffmpeg must be executable, mode={tool_mode:o}"
        );
    }
    fs::remove_dir_all(&kept).unwrap();
    let _ = fs::remove_dir_all(&root);
}

#[cfg(target_os = "linux")]
#[test]
fn smoke_linux_runs_executable_checks_proc_ports_and_stops_process_group() {
    use std::os::unix::fs::PermissionsExt;
    let root = temp_root("smoke-linux-live");
    make_fake_project(&root);
    // A long-running shell script with a child process: stays alive without ports.
    let script = "#!/bin/sh\nsleep 30 &\nwait\n";
    let linux_pkg = root.join("release").join(".nsh-out-linux").join(APP_NAME);
    fs::write(linux_pkg.join(LINUX_MAIN), script).unwrap();
    fs::set_permissions(
        linux_pkg.join(LINUX_MAIN),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    ok(&root, &["package", "--target", "linux", "--skip-build"]);

    let out = run(&root, &["smoke", "--target", "linux", "--wait", "1"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "live script smoke should pass\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(stdout.contains("仍在运行"), "{stdout}");
    assert!(stdout.contains("/proc 检查未监听 TCP 端口"), "{stdout}");
    assert!(stdout.contains("PASS"), "{stdout}");
    assert!(stdout.contains("已清理临时目录"), "{stdout}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn smoke_rejects_tar_traversal_and_cleans_up() {
    let root = temp_root("smoke-tar-evil");
    make_fake_project(&root);
    let evil = root.join("evil.tar.gz");
    write_tar_gz(
        &evil,
        &[
            ("evil-top/a.txt", b"ok"),
            ("evil-top/../escape.txt", b"bad"),
        ],
    );
    let before = count_smoke_dirs();
    let out = run(
        &root,
        &[
            "smoke",
            "--target",
            "linux",
            "--archive",
            &evil.to_string_lossy(),
            "--wait",
            "1",
        ],
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "traversal tar must not pass smoke");
    assert!(
        stderr.contains("含空段") || stderr.contains(".."),
        "expected traversal rejection, got: {stderr}"
    );
    assert!(!root.join("escape.txt").exists());
    assert_eq!(
        count_smoke_dirs(),
        before,
        "temp extraction dir must be cleaned after failed extraction"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn package_linux_accepts_desktop_exec_and_legacy_display_name_fallbacks() {
    // 1) An executable named only by .desktop Exec= is located and kept under that name.
    let root = temp_root("linux-exec-fallback");
    make_fake_project(&root);
    let pkg = root.join("release").join(".nsh-out-linux").join(APP_NAME);
    fs::rename(pkg.join(LINUX_MAIN), pkg.join("CustomLauncher")).unwrap();
    fs::write(
        pkg.join("com.hu568.re4x.desktop"),
        format!("[Desktop Entry]\nType=Application\nName={APP_NAME}\nExec=CustomLauncher\n"),
    )
    .unwrap();
    let stdout = ok(&root, &["package", "--target", "linux", "--skip-build"]);
    assert!(stdout.contains("CustomLauncher"), "{stdout}");
    let top = linux_top();
    let stage = root.join("release").join(&top);
    assert!(stage.join("CustomLauncher").is_file());
    assert!(!stage.join(LINUX_MAIN).exists());
    let entries = read_targz_entries(&root.join("release").join(format!("{top}.tar.gz")));
    assert!(
        entries
            .iter()
            .any(|(n, _, mode)| n == &format!("{top}/CustomLauncher") && mode & 0o111 != 0)
    );
    let _ = fs::remove_dir_all(&root);

    // 2) Docs-era/legacy output using the display name with spaces still works.
    let root = temp_root("linux-legacy-name");
    make_fake_project(&root);
    let pkg = root.join("release").join(".nsh-out-linux").join(APP_NAME);
    fs::rename(pkg.join(LINUX_MAIN), pkg.join(APP_NAME)).unwrap();
    let _ = ok(&root, &["package", "--target", "linux", "--skip-build"]);
    let top = linux_top();
    let stage = root.join("release").join(&top);
    assert!(stage.join(APP_NAME).is_file());
    assert!(!stage.join(LINUX_MAIN).exists());
    let entries = read_targz_entries(&root.join("release").join(format!("{top}.tar.gz")));
    assert!(
        entries
            .iter()
            .any(|(n, _, mode)| n == &format!("{top}/{APP_NAME}") && mode & 0o111 != 0)
    );
    // Smoke's executable lookup also accepts the spaced fallback (spawn of the
    // fake bytes fails on its own, not because the main program was not found).
    let out = run(&root, &["smoke", "--target", "linux", "--wait", "1"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("无法启动") || stderr.contains("提前退出"),
        "{stderr}"
    );
    assert!(!stderr.contains("没有找到 Linux 主程序"), "{stderr}");
    let _ = fs::remove_dir_all(&root);
}

#[cfg(target_os = "linux")]
#[test]
fn package_linux_real_nsh_probe_skip_build_if_present() {
    let probe = std::env::var_os("RE4X_LINUX_REAL_PROBE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/re4x-nsh-package-probe").join(APP_NAME));
    if !probe.join(LINUX_MAIN).is_file() {
        if std::env::var_os("RE4X_REQUIRE_LINUX_REAL_PROBE").is_some() {
            panic!(
                "RE4X_REQUIRE_LINUX_REAL_PROBE is set but the real probe is missing: {}",
                probe.display()
            );
        }
        eprintln!(
            "note: real Linux NSH probe not present at {}; skipping real-layout check",
            probe.display()
        );
        return;
    }
    let root = temp_root("real-linux-probe");
    make_fake_project(&root);
    let dst = root.join("release").join(".nsh-out-linux").join(APP_NAME);
    fs::remove_dir_all(&dst).unwrap();
    copy_dir_all(&probe, &dst);
    let stdout = ok(&root, &["package", "--target", "linux", "--skip-build"]);
    assert!(stdout.contains("RE4xSDEnhance"), "{stdout}");
    let top = linux_top();
    let stage = root.join("release").join(&top);
    // The real NSH output directory keeps the display name with spaces while the
    // executable is RE4xSDEnhance; xtask preserves both names.
    assert!(stage.join(LINUX_MAIN).is_file());
    assert!(!stage.join(APP_NAME).exists());
    assert_eq!(
        fs::read(stage.join(LINUX_MAIN)).unwrap(),
        fs::read(probe.join(LINUX_MAIN)).unwrap()
    );
    for rel in [
        "com.hu568.re4x.desktop",
        "com.hu568.re4x.metainfo.xml",
        "com.hu568.re4x.png",
        "nsh/app.json",
        "nsh/bundle.nshc",
    ] {
        assert!(
            stage.join(rel).is_file(),
            "real probe file missing from stage: {rel}"
        );
    }
    assert!(
        fs::read_to_string(stage.join("com.hu568.re4x.desktop"))
            .unwrap()
            .contains("Exec=RE4xSDEnhance")
    );
    let tar_gz = root.join("release").join(format!("{top}.tar.gz"));
    let entries = read_targz_entries(&tar_gz);
    assert_eq!(entries.len(), 14, "real probe files + xtask tools/docs");
    let entry = entries
        .iter()
        .find(|(n, _, _)| n == &format!("{top}/{LINUX_MAIN}"))
        .unwrap_or_else(|| panic!("real executable missing from tar.gz entries"));
    assert_ne!(
        entry.2 & 0o111,
        0,
        "RE4xSDEnhance must keep executable bits in tar.gz, mode={:o}",
        entry.2
    );
    let real_size = fs::metadata(probe.join(LINUX_MAIN)).unwrap().len() as usize;
    assert!(
        real_size > 10_000_000,
        "real probe executable should be a full runner, size={real_size}"
    );
    assert_eq!(
        entry.1.len(),
        real_size,
        "tar.gz must preserve the full real NSH executable"
    );
    assert!(
        !entries
            .iter()
            .any(|(n, _, _)| n.ends_with(&format!("/{APP_NAME}"))),
        "spaced executable must not appear"
    );
    let _ = fs::remove_dir_all(&root);
}

// Keep the unused-import warning away when only some tests are compiled on a
// platform: this helper writes files for ad-hoc debugging if needed.
#[allow(dead_code)]
fn write_text(path: &Path, text: &str) {
    let mut f = File::create(path).unwrap();
    f.write_all(text.as_bytes()).unwrap();
}
