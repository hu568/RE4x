//! xtask - build, test, version and release helper for RE4x SD Enhance.
//!
//! This crate is independent of the app crate and of NSH at compile time: it
//! only invokes the `nsh` executable found at runtime.
//!
//! Usage (from the repository root):
//!   cargo run --manifest-path xtask/Cargo.toml -- check [ARGS...]
//!   cargo run --manifest-path xtask/Cargo.toml -- test [ARGS...]
//!   cargo run --manifest-path xtask/Cargo.toml -- package [--skip-build] [--extreme] [--upx <path>]
//!   cargo run --manifest-path xtask/Cargo.toml -- version [X.Y.Z] [--build N]
//!   cargo run --manifest-path xtask/Cargo.toml -- smoke [--zip <zip>] [--wait <sec>] [--keep]
//!
//! Global option: --root <repo root> (default: RE4X_ROOT, the parent of this
//! crate at compile time, or the nearest ancestor of the current directory /
//! executable that contains app/nsh.json).

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tar::{Archive as TarArchive, Builder as TarBuilder, EntryType, Header as TarHeader};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const APP_DIR: &str = "app";
/// Filter-only runtime tool mapping per target: `(source under tools/, release under tools/)`.
/// Windows ships only the self-built ffmpeg (which embeds realesrgan and needs no
/// vcomp140.dll); Linux maps its staged tool to the extensionless `tools/ffmpeg`.
const WINDOWS_TOOLS: [(&str, &str); 1] = [("ffmpeg.exe", "ffmpeg.exe")];
const LINUX_TOOLS: [(&str, &str); 1] = [("linux/ffmpeg", "ffmpeg")];
const MODELS_PREFIX: &str = "tools/models/";
const DOCS_REQUIRED: [&str; 3] = ["README.md", "LICENSE", "RELEASE_INFO.txt"];
const DOCS_OPTIONAL: [&str; 1] = ["CHANGELOG.md"];
const DOCS_DIR: &str = "docs";
const NSH_OUT_REL_WINDOWS: &str = "release/.nsh-out";
const NSH_OUT_REL_LINUX: &str = "release/.nsh-out-linux";
const RELEASE_PREFIX: &str = "RE4x-SD-Enhance";
const EMBEDDED_BASELINE: &str = include_str!("../tools-baseline.sha256");

/// NSH 0.10.1 names a packaged Linux executable by removing all whitespace from
/// the app name: app name "RE4x SD Enhance" becomes executable "RE4xSDEnhance"
/// (the output directory keeps the display name with spaces). Keep this pure
/// so unit tests pin the measured mapping.
fn strip_whitespace_name(name: &str) -> String {
    name.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Build/package/smoke target. Both targets carry their OS and architecture in
/// the release directory/archive name, so Windows and Linux releases of the same
/// version live side by side and never overwrite the historical v3.0.0 release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Windows,
    Linux,
}

impl Target {
    fn name(self) -> &'static str {
        match self {
            Target::Windows => "windows",
            Target::Linux => "linux",
        }
    }

    fn parse(raw: &str) -> Result<Target, String> {
        match raw {
            "windows" => Ok(Target::Windows),
            "linux" => Ok(Target::Linux),
            other => Err(format!("--target 仅支持 windows 或 linux，收到: {other}")),
        }
    }

    /// The target of the host this xtask was compiled for. Windows stays the
    /// default on Windows; a Linux build defaults to Linux.
    fn host_default() -> Result<Target, String> {
        if cfg!(target_os = "windows") {
            Ok(Target::Windows)
        } else if cfg!(target_os = "linux") {
            Ok(Target::Linux)
        } else {
            Err("当前宿主不受支持；请显式传 --target windows 或 --target linux".to_string())
        }
    }

    /// `(source under tools/, release path under tools/)` runtime tools.
    fn runtime_tools(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Target::Windows => &WINDOWS_TOOLS,
            Target::Linux => &LINUX_TOOLS,
        }
    }

    /// Relative NSH output dir; targets never delete each other's output.
    fn nsh_out_rel(self) -> &'static str {
        match self {
            Target::Windows => NSH_OUT_REL_WINDOWS,
            Target::Linux => NSH_OUT_REL_LINUX,
        }
    }

    fn release_top(self, version: &str, arch: &str) -> String {
        format!("{RELEASE_PREFIX}-v{version}-{}-{arch}", self.name())
    }

    fn archive_ext(self) -> &'static str {
        match self {
            Target::Windows => "zip",
            Target::Linux => "tar.gz",
        }
    }

    fn archive_name(self, version: &str, arch: &str) -> String {
        format!("{}.{}", self.release_top(version, arch), self.archive_ext())
    }

    fn archive_path(self, root: &Path, version: &str, arch: &str) -> PathBuf {
        root.join("release").join(self.archive_name(version, arch))
    }

    /// Windows keeps `<Name>.exe`. Linux's real NSH package strips all
    /// whitespace from the app name (RE4x SD Enhance -> RE4xSDEnhance); the
    /// display name, output directory and archive keep spaces untouched.
    fn main_program_name(self, app_name: &str) -> String {
        match self {
            Target::Windows => format!("{app_name}.exe"),
            Target::Linux => strip_whitespace_name(app_name),
        }
    }
}

/// 仅从组装好的发行目录中剔除的 NSH 运行时文件（NSH 自己的输出保持不动）。
///
/// NSH 0.10.1 对带 Rust UI set 的应用总会保留 `shader` 特性，所以会在 runner
/// 旁放 DirectX Shader Compiler（dxcompiler.dll，约 22 MB）及其许可证。RE4x 的
/// TSX 与 Rust 代码都没有挂 Shader / ScreenEffect / 转场 shader；NSH 的 GPU
/// 渲染器只在第一次挂载 shader 时创建，因此这个 DLL 在本应用里不会被加载。
/// 不随包分发它（以及只为它存在的许可证文本），可让发行目录和 zip 小约 22 MB。
/// 如果以后加了任何 shader 用法，必须把这里删掉。
const UNUSED_NSH_RUNTIME_FILES: [&str; 4] = [
    "dxcompiler.dll",
    "dxcompiler.LICENSE-LLVM.txt",
    "dxcompiler.LICENSE-MIT.txt",
    "dxcompiler.LICENSE-MS.txt",
];

/// Cargo 的 `runner` profile 覆盖（经环境变量，Cargo 会读 `CARGO_PROFILE_RUNNER_*`），
/// 只用于 `xtask package` 调用的 `nsh package`，不影响 debug 检查/测试。
/// - `panic = "abort"`：省掉 unwind 表与 landing pad，实测 exe −3.36 MB；代价是
///   native 模块里的 panic 会终止进程，而不是被 NSH 的 catch_unwind 变成 Promise reject。
/// - `opt-level = "z"`：比 s 进一步优先压缩机器码；本机同源码 A/B 再省
///   2,140,672 B（19,366,912 → 17,226,240 B），耗时由编译/压缩换取。
const RUNNER_PROFILE_ENV: [(&str, &str); 2] = [
    ("CARGO_PROFILE_RUNNER_PANIC", "abort"),
    ("CARGO_PROFILE_RUNNER_OPT_LEVEL", "z"),
];

/// `--extreme` 只编译 RE4x 实际需要的宿主功能。NSH 的安全默认会保留
/// net/svg/webp（因为图片 URL 和格式是运行时数据）；本应用明确只读本地文件、
/// 不发网络请求、不接受 SVG，但保留 WebP 预览解码。若以后增加远程图片/fetch、
/// SVG 图片或 Shader/ScreenEffect，必须把相应功能加回并重新验证。
const EXTREME_RUNNER_FEATURES: &str = "js,webp";
const EXTREME_RUNNER_CRATE: &str = "nsh-app-re4x-native-windows-app";
const EXTREME_RUNNER_REL: &str = "app/target/runner/nsh-app-re4x-native-windows-app.exe";
/// UPX must leave its first icon group uncompressed. `--compress-icons=3`
/// compresses the application's own icon too: Explorer then shows the generic
/// default executable icon even though nsh/icon.ico still gives windows an icon.
const UPX_ARGS: [&str; 4] = ["--ultra-brute", "--lzma", "--compress-icons=2", "-o"];

fn print_usage() {
    println!("xtask - RE4x SD Enhance build/release helper");
    println!();
    println!("Usage: xtask [--root <dir>] <command> [options]");
    println!();
    println!("Commands:");
    println!("  check [ARGS...]             Run \"nsh check app\" (extra args go to nsh)");
    println!("  test [ARGS...]              Run \"nsh test app\" (extra args go to nsh)");
    println!("  package [--target windows|linux] [--skip-build] [--extreme] [--upx <upx.exe>]");
    println!("                              Build (unless --skip-build) and assemble the target's");
    println!(
        "                              release/RE4x-SD-Enhance-v<ver>-<target>-<arch>/ + archive"
    );
    println!(
        "                              (.zip on Windows, .tar.gz on Linux); verifies only that"
    );
    println!(
        "                              target's tools hashes; --extreme/--upx are Windows-only"
    );
    println!("  version                     Print app/nsh.json version");
    println!("  version X.Y.Z               Set app/nsh.json version and bump build");
    println!("  version --build N           Set app/nsh.json build only");
    println!("  version X.Y.Z --build N     Set both");
    println!(
        "  smoke [--target windows|linux] [--archive <file>|--zip <zip>] [--wait <sec>] [--keep]"
    );
    println!(
        "                              Extract the target's release archive into a fresh temp dir,"
    );
    println!(
        "                              launch its executable with a sanitized PATH, verify it stays"
    );
    println!(
        "                              alive and listens on no TCP port, then kill it; clean up"
    );
    println!(
        "                              unless --keep. --target defaults to the host platform."
    );
    println!();
    println!("nsh lookup: NSH env -> %LOCALAPPDATA%/nsh/bin/nsh.exe -> PATH (nsh/nsh.exe)");
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match run(&args) {
        Ok(code) => std::process::exit(code),
        Err(msg) => {
            eprintln!("xtask: error: {msg}");
            std::process::exit(1);
        }
    }
}

fn run(args: &[String]) -> Result<i32, String> {
    let mut root_arg: Option<String> = None;
    let mut rest: &[String] = args;
    while let Some(first) = rest.first() {
        if first == "--root" {
            let value = rest
                .get(1)
                .ok_or_else(|| "--root 需要一个目录参数".to_string())?;
            root_arg = Some(value.clone());
            rest = &rest[2..];
        } else if let Some(value) = first.strip_prefix("--root=") {
            root_arg = Some(value.to_string());
            rest = &rest[1..];
        } else {
            break;
        }
    }
    let Some(cmd) = rest.first() else {
        print_usage();
        return Ok(0);
    };
    let tail = &rest[1..];
    if matches!(cmd.as_str(), "-h" | "--help" | "help") {
        print_usage();
        return Ok(0);
    }
    let root = resolve_root(root_arg.as_deref())?;
    match cmd.as_str() {
        "check" => cmd_nsh(&root, true, tail),
        "test" => cmd_nsh(&root, false, tail),
        "package" => cmd_package(&root, tail),
        "version" => cmd_version(&root, tail),
        "smoke" => cmd_smoke(&root, tail),
        other => Err(format!("未知子命令: {other}（xtask --help 查看用法）")),
    }
}

// ---------------------------------------------------------------------------
// Root and nsh discovery
// ---------------------------------------------------------------------------

fn is_repo_root(dir: &Path) -> bool {
    dir.join(APP_DIR).join("nsh.json").is_file()
}

fn resolve_root(explicit: Option<&str>) -> Result<PathBuf, String> {
    if let Some(p) = explicit {
        let pb = PathBuf::from(p);
        if is_repo_root(&pb) {
            return Ok(pb);
        }
        return Err(format!(
            "--root 指向的目录没有 app/nsh.json: {}",
            pb.display()
        ));
    }
    if let Some(p) = env::var_os("RE4X_ROOT") {
        if !p.is_empty() {
            let pb = PathBuf::from(p);
            if is_repo_root(&pb) {
                return Ok(pb);
            }
            return Err(format!(
                "RE4X_ROOT 指向的目录没有 app/nsh.json: {}",
                pb.display()
            ));
        }
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if let Some(parent) = manifest_dir.parent() {
        if is_repo_root(parent) {
            return Ok(parent.to_path_buf());
        }
    }
    if let Ok(cwd) = env::current_dir() {
        for anc in cwd.ancestors() {
            if is_repo_root(anc) {
                return Ok(anc.to_path_buf());
            }
        }
    }
    if let Ok(exe) = env::current_exe() {
        for anc in exe.ancestors().skip(1) {
            if is_repo_root(anc) {
                return Ok(anc.to_path_buf());
            }
        }
    }
    Err("找不到仓库根（含 app/nsh.json 的目录）；请在仓库内运行，或用 --root <目录> / RE4X_ROOT 指定".to_string())
}

fn resolve_nsh() -> Result<PathBuf, String> {
    if let Some(v) = env::var_os("NSH") {
        if !v.is_empty() {
            let p = PathBuf::from(&v);
            if p.is_file() {
                return Ok(p);
            }
            return Err(format!("环境变量 NSH 指向的 nsh 不存在: {}", p.display()));
        }
    }
    if let Some(local) = env::var_os("LOCALAPPDATA") {
        let p = PathBuf::from(&local)
            .join("nsh")
            .join("bin")
            .join("nsh.exe");
        if p.is_file() {
            return Ok(p);
        }
    }
    if let Some(path) = env::var_os("PATH") {
        for dir in env::split_paths(&path) {
            for name in ["nsh.exe", "nsh"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
    }
    Err("找不到 nsh (需要 NSH 0.10.1)：请安装 NSH，或设置环境变量 NSH=<nsh.exe 的完整路径>，或把 nsh 所在目录加入 PATH".to_string())
}

fn display_command(nsh: &Path, args: &[String]) -> String {
    let mut parts: Vec<String> = vec![format!("\"{}\"", nsh.display())];
    for a in args {
        if a.contains(' ') {
            parts.push(format!("\"{a}\""));
        } else {
            parts.push(a.clone());
        }
    }
    parts.join(" ")
}

/// Run nsh with inherited stdio and the inherited environment; returns its exit code.
fn run_nsh(nsh: &Path, root: &Path, args: &[String]) -> Result<i32, String> {
    run_nsh_with_env(nsh, root, args, &[])
}

/// Like [`run_nsh`], with extra environment variables set for the child only.
fn run_nsh_with_env(
    nsh: &Path,
    root: &Path,
    args: &[String],
    envs: &[(&str, &str)],
) -> Result<i32, String> {
    println!("[xtask] {}", display_command(nsh, args));
    let mut command = Command::new(nsh);
    command
        .args(args)
        .current_dir(root)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    for (name, value) in envs {
        command.env(name, value);
        println!("[xtask] 仅本次构建: {name}={value}");
    }
    let status = command
        .status()
        .map_err(|e| format!("无法运行 nsh ({}): {e}", nsh.display()))?;
    status
        .code()
        .ok_or_else(|| format!("nsh 被信号终止 (status: {status})"))
}

fn cmd_nsh(root: &Path, is_check: bool, extra: &[String]) -> Result<i32, String> {
    let nsh = resolve_nsh()?;
    let verb = if is_check { "check" } else { "test" };
    let mut args: Vec<String> = vec![verb.to_string(), APP_DIR.to_string()];
    args.extend(extra.iter().cloned());
    let code = run_nsh(&nsh, root, &args)?;
    if code != 0 {
        eprintln!("xtask: nsh {verb} 失败（退出码 {code}）");
    }
    Ok(code)
}

// ---------------------------------------------------------------------------
// app/nsh.json reading and version updates
// ---------------------------------------------------------------------------

struct AppMeta {
    name: String,
    version: String,
    build: u64,
}

fn read_nsh_json(root: &Path) -> Result<(Value, String), String> {
    let path = root.join(APP_DIR).join("nsh.json");
    let text =
        fs::read_to_string(&path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    let value: Value =
        serde_json::from_str(&text).map_err(|e| format!("解析 {} 失败: {e}", path.display()))?;
    Ok((value, text))
}

fn meta_from_value(value: &Value) -> Result<AppMeta, String> {
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "app/nsh.json 缺少非空字符串字段 name".to_string())?
        .to_string();
    let version = value
        .get("version")
        .and_then(Value::as_str)
        .ok_or_else(|| "app/nsh.json 缺少字符串字段 version".to_string())?
        .to_string();
    let build = value
        .get("build")
        .and_then(Value::as_u64)
        .ok_or_else(|| "app/nsh.json 缺少非负整数字段 build".to_string())?;
    Ok(AppMeta {
        name,
        version,
        build,
    })
}

fn validate_version(version: &str) -> Result<(), String> {
    let parts: Vec<String> = version.split('.').map(str::to_string).collect();
    let ok = parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 6 && p.bytes().all(|b| b.is_ascii_digit()));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "版本号必须是三段式数字 X.Y.Z（如 3.0.0），收到: {version}"
        ))
    }
}

/// Net number of top-level braces opened by one JSON line outside of strings.
fn brace_delta(line: &str) -> i32 {
    let mut delta = 0i32;
    let mut in_string = false;
    let mut escaped = false;
    for c in line.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
        } else {
            match c {
                '"' => in_string = true,
                '{' => delta += 1,
                '}' => delta -= 1,
                _ => {}
            }
        }
    }
    delta
}

/// Replace the value of a top-level field line by line, keeping the rest of
/// app/nsh.json byte-for-byte identical. `literal` is the JSON value text
/// (for example a quoted string or a number).
fn replace_top_level_field(text: &str, key: &str, literal: &str) -> Result<String, String> {
    let needle = format!("\"{key}\"");
    let mut out = String::with_capacity(text.len() + literal.len());
    let mut depth = 0i32;
    let mut found = 0usize;
    for line in text.split_inclusive('\n') {
        let (body, newline) = if let Some(b) = line.strip_suffix("\r\n") {
            (b, "\r\n")
        } else if let Some(b) = line.strip_suffix('\n') {
            (b, "\n")
        } else {
            (line, "")
        };
        let trimmed = body.trim_start();
        let mut replaced = false;
        // Top-level fields sit at depth 1 inside the outer object; nested
        // objects (for example a config block with its own version) are deeper.
        if depth == 1 && trimmed.starts_with(&needle) {
            let after = &trimmed[needle.len()..];
            let after_trim = after.trim_start();
            if after_trim.starts_with(':') {
                let colon = body
                    .find(':')
                    .ok_or_else(|| format!("app/nsh.json 的 {key} 行缺少冒号"))?;
                let comma = if body.trim_end().ends_with(',') {
                    ","
                } else {
                    ""
                };
                out.push_str(&body[..=colon]);
                out.push(' ');
                out.push_str(literal);
                out.push_str(comma);
                out.push_str(newline);
                found += 1;
                replaced = true;
            }
        }
        if !replaced {
            out.push_str(line);
        }
        depth += brace_delta(body);
    }
    if found != 1 {
        return Err(format!(
            "app/nsh.json 中找不到唯一的顶层字段 {key}（找到 {found} 个）"
        ));
    }
    Ok(out)
}

fn write_file_atomic(path: &Path, content: &str) -> Result<(), String> {
    let tmp = path.with_extension("json.xtask-tmp");
    fs::write(&tmp, content).map_err(|e| format!("写入 {} 失败: {e}", tmp.display()))?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("替换 {} 失败: {e}", path.display()));
    }
    Ok(())
}

fn cmd_version(root: &Path, args: &[String]) -> Result<i32, String> {
    let mut new_version: Option<String> = None;
    let mut new_build: Option<u64> = None;
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--build" {
            let raw = args
                .get(i + 1)
                .ok_or_else(|| "--build 需要一个正整数".to_string())?;
            let n: u64 = raw
                .parse()
                .map_err(|_| format!("--build 需要正整数，收到: {raw}"))?;
            new_build = Some(n);
            i += 2;
            continue;
        }
        if let Some(raw) = a.strip_prefix("--build=") {
            let n: u64 = raw
                .parse()
                .map_err(|_| format!("--build 需要正整数，收到: {raw}"))?;
            new_build = Some(n);
        } else if a.starts_with('-') {
            return Err(format!("未知的 version 参数: {a}"));
        } else if new_version.is_none() {
            validate_version(a)?;
            new_version = Some(a.clone());
        } else {
            return Err(format!("多余的参数: {a}"));
        }
        i += 1;
    }
    if let Some(b) = new_build {
        if b == 0 {
            return Err("build 必须 >= 1".to_string());
        }
    }
    let (value, text) = read_nsh_json(root)?;
    let meta = meta_from_value(&value)?;
    if new_version.is_none() && new_build.is_none() {
        println!("{}", meta.version);
        return Ok(0);
    }
    let target_version = new_version.clone().unwrap_or_else(|| meta.version.clone());
    let bump = new_version.is_some();
    let target_build = match new_build {
        Some(b) => b,
        None if bump => meta.build + 1,
        None => meta.build,
    };
    if target_version == meta.version && target_build == meta.build {
        println!(
            "app/nsh.json: version {} build {} (未变化)",
            meta.version, meta.build
        );
        return Ok(0);
    }
    let mut updated = replace_top_level_field(&text, "version", &format!("\"{target_version}\""))?;
    updated = replace_top_level_field(&updated, "build", &target_build.to_string())?;
    let reparsed: Value = serde_json::from_str(&updated)
        .map_err(|e| format!("更新后的 app/nsh.json 不是合法 JSON: {e}"))?;
    let check = meta_from_value(&reparsed)?;
    if check.version != target_version || check.build != target_build {
        return Err("内部错误：更新后的 app/nsh.json 校验失败".to_string());
    }
    let path = root.join(APP_DIR).join("nsh.json");
    write_file_atomic(&path, &updated)?;
    println!(
        "app/nsh.json: version {} -> {}, build {} -> {}",
        meta.version, target_version, meta.build, target_build
    );
    Ok(0)
}

// ---------------------------------------------------------------------------
// Hashing and the tools baseline
// ---------------------------------------------------------------------------

struct BaselineEntry {
    hash: String,
    rel: String,
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parse_baseline(text: &str) -> Result<Vec<BaselineEntry>, String> {
    let mut entries: Vec<BaselineEntry> = Vec::new();
    for (idx, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut it = line.split_whitespace();
        let hash = it
            .next()
            .ok_or_else(|| format!("基线第 {} 行缺少哈希", idx + 1))?;
        let path = it
            .next()
            .ok_or_else(|| format!("基线第 {} 行缺少路径", idx + 1))?;
        if !is_sha256_hex(hash) {
            return Err(format!(
                "基线第 {} 行不是 64 位十六进制 sha256: {hash}",
                idx + 1
            ));
        }
        if it.next().is_some() {
            return Err(format!(
                "基线第 {} 行有多余内容（路径中不应有空白）",
                idx + 1
            ));
        }
        let rel = path.replace('\\', "/");
        let rel = rel.trim_start_matches("./").to_string();
        if rel.is_empty()
            || rel.starts_with('/')
            || rel.split('/').any(|s| s == ".." || s.is_empty())
        {
            return Err(format!("基线第 {} 行路径无效: {path}", idx + 1));
        }
        if entries.iter().any(|e| e.rel.eq_ignore_ascii_case(&rel)) {
            return Err(format!("基线第 {} 行路径重复: {rel}", idx + 1));
        }
        entries.push(BaselineEntry {
            hash: hash.to_ascii_lowercase(),
            rel,
        });
    }
    if entries.is_empty() {
        return Err("基线为空".to_string());
    }
    Ok(entries)
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("打开 {} 失败: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest.iter() {
        write!(&mut out, "{b:02x}").expect("writing to a String cannot fail");
    }
    Ok(out)
}

fn load_baseline(root: &Path) -> Result<Vec<BaselineEntry>, String> {
    let embedded = parse_baseline(EMBEDDED_BASELINE)
        .map_err(|e| format!("内置基线 xtask/tools-baseline.sha256 无效: {e}"))?;
    let plan_path = root.join("PLAN").join("tools-baseline.sha256");
    if plan_path.is_file() {
        let text = fs::read_to_string(&plan_path)
            .map_err(|e| format!("读取 {} 失败: {e}", plan_path.display()))?;
        let plan =
            parse_baseline(&text).map_err(|e| format!("{} 无效: {e}", plan_path.display()))?;
        let same = plan.len() == embedded.len()
            && plan.iter().all(|p| {
                embedded.iter().any(|e| {
                    e.rel.eq_ignore_ascii_case(&p.rel) && e.hash.eq_ignore_ascii_case(&p.hash)
                })
            });
        if same {
            println!(
                "[package] 基线: PLAN/tools-baseline.sha256（{} 项，与内置基线一致）",
                plan.len()
            );
        } else {
            eprintln!(
                "[package] warning: PLAN/tools-baseline.sha256 与内置 xtask/tools-baseline.sha256 不同；本次以 PLAN 为准（请同步更新内置基线）"
            );
            println!(
                "[package] 基线: PLAN/tools-baseline.sha256（{} 项）",
                plan.len()
            );
        }
        Ok(plan)
    } else {
        println!(
            "[package] 基线: 内置 xtask/tools-baseline.sha256（{} 项；未找到 PLAN/tools-baseline.sha256）",
            embedded.len()
        );
        Ok(embedded)
    }
}

struct FileFact {
    rel: String,
    sha256: String,
}

/// One baseline entry selected for a target. `source_rel` is where the file
/// lives in the repository (`tools/...`); `release_rel` is where it must land
/// in the assembled release (`tools/...`). They differ for Linux's staged tool.
#[derive(Clone, Debug, PartialEq, Eq)]
struct StagedBaseline {
    source_rel: String,
    release_rel: String,
    hash: String,
}

/// Select only the baseline entries belonging to `target`: its runtime tools
/// (required; mapped to their release names) and the shared `tools/models/`
/// entries. Windows tools are ignored for Linux and vice versa, so a baseline
/// may describe both platforms at once without one target requiring the other's
/// binaries.
fn select_target_baseline(
    target: Target,
    baseline: &[BaselineEntry],
) -> Result<Vec<StagedBaseline>, String> {
    let mut selected: Vec<StagedBaseline> = Vec::new();
    for (source_under_tools, release_under_tools) in target.runtime_tools() {
        let expected_source = format!("tools/{source_under_tools}");
        let release_rel = format!("tools/{release_under_tools}");
        let entry = baseline
            .iter()
            .find(|e| e.rel.eq_ignore_ascii_case(&expected_source))
            .ok_or_else(|| {
                format!(
                    "tools 基线缺少 {} 目标的运行时工具条目: {expected_source}（请在基线和 tools/ 中补齐该工具）",
                    target.name()
                )
            })?;
        if selected
            .iter()
            .any(|s| s.release_rel.eq_ignore_ascii_case(&release_rel))
        {
            return Err(format!("tools 基线映射到同一发行路径: {release_rel}"));
        }
        selected.push(StagedBaseline {
            source_rel: entry.rel.clone(),
            release_rel,
            hash: entry.hash.clone(),
        });
    }
    for entry in baseline.iter().filter(|e| e.rel.starts_with(MODELS_PREFIX)) {
        if selected
            .iter()
            .any(|s| s.release_rel.eq_ignore_ascii_case(&entry.rel))
        {
            return Err(format!("tools 基线路径重复: {}", entry.rel));
        }
        selected.push(StagedBaseline {
            source_rel: entry.rel.clone(),
            release_rel: entry.rel.clone(),
            hash: entry.hash.clone(),
        });
    }
    if !selected
        .iter()
        .any(|s| s.release_rel.starts_with(MODELS_PREFIX))
    {
        return Err(format!(
            "tools 基线缺少 {} 目标共用的模型条目（tools/models/...）",
            target.name()
        ));
    }
    Ok(selected)
}

fn verify_one_baseline_file(
    base_dir: &Path,
    rel: &str,
    expected_hash: &str,
    label: &str,
) -> Result<String, String> {
    let path = base_dir.join(rel);
    if !path.is_file() {
        return Err(format!(
            "[{label}] 缺少基线文件: {}（期望 sha256 {}）",
            path.display(),
            expected_hash
        ));
    }
    let actual = sha256_file(&path)?;
    if !actual.eq_ignore_ascii_case(expected_hash) {
        return Err(format!(
            "[{label}] 文件与基线不一致: {rel}\n  期望 sha256 {expected_hash}\n  实际 sha256 {actual}"
        ));
    }
    Ok(actual)
}

/// Verify the selected entries in the repository (`source_rel`) and return
/// their measured facts.
fn verify_source_tools(root: &Path, selected: &[StagedBaseline]) -> Result<Vec<FileFact>, String> {
    let mut facts = Vec::with_capacity(selected.len());
    for entry in selected {
        let actual = verify_one_baseline_file(root, &entry.source_rel, &entry.hash, "source")?;
        facts.push(FileFact {
            rel: entry.release_rel.clone(),
            sha256: actual,
        });
    }
    Ok(facts)
}

/// Verify the selected entries where they actually landed in the staged
/// release (`release_rel`) and return facts keyed by release path.
fn verify_staged_tools(
    stage_dir: &Path,
    selected: &[StagedBaseline],
) -> Result<Vec<FileFact>, String> {
    let mut facts = Vec::with_capacity(selected.len());
    for entry in selected {
        let actual =
            verify_one_baseline_file(stage_dir, &entry.release_rel, &entry.hash, "staged")?;
        facts.push(FileFact {
            rel: entry.release_rel.clone(),
            sha256: actual,
        });
    }
    Ok(facts)
}

/// Refuse cross-platform binaries or retired filter-only tools that should
/// never reach a release directory for `target`.
fn audit_release_tree(target: Target, stage_dir: &Path) -> Result<(), String> {
    let files = walk_files(stage_dir, "")?;
    match target {
        Target::Linux => {
            for rel in &files {
                let lower = rel.to_ascii_lowercase();
                if lower.ends_with(".exe") || lower.ends_with(".dll") {
                    return Err(format!("Linux 发行目录不允许包含 Windows 二进制: {rel}"));
                }
                if lower.starts_with("tools/linux/") {
                    return Err(format!("Linux 发行目录保留了暂存路径而非发行映射: {rel}"));
                }
            }
        }
        Target::Windows => {
            for rel in &files {
                let lower = rel.to_ascii_lowercase();
                if lower.starts_with("tools/linux/") || lower == "tools/ffmpeg" {
                    return Err(format!("Windows 发行目录包含 Linux 工具: {rel}"));
                }
                if lower == "tools/realesrgan-ncnn-vulkan.exe" || lower == "tools/vcomp140.dll" {
                    return Err(format!(
                        "Windows 发行目录包含 filter-only 已移除的工具: {rel}"
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Validate an archive entry name before extracting it. Used for both zip and
/// tar.gz so neither can escape the extraction directory on any host.
fn validate_archive_entry_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("条目名为空".to_string());
    }
    if name.contains('\\') || name.starts_with('/') {
        return Err(format!("条目使用反斜杠或是绝对路径: {name}"));
    }
    if name.contains(':') {
        return Err(format!("条目含冒号（盘符/ADS）: {name}"));
    }
    if name
        .split('/')
        .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return Err(format!("条目路径含空段、. 或 ..: {name}"));
    }
    Ok(())
}

fn walk_files(dir: &Path, prefix: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    let rd = fs::read_dir(dir).map_err(|e| format!("读取目录 {} 失败: {e}", dir.display()))?;
    for entry in rd {
        let entry = entry.map_err(|e| format!("读取目录 {} 失败: {e}", dir.display()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let path = entry.path();
        let meta = fs::metadata(&path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
        if meta.is_dir() {
            let mut sub = walk_files(&path, &rel)?;
            out.append(&mut sub);
        } else if meta.is_file() {
            out.push(rel);
        } else {
            return Err(format!("不支持的文件类型: {}", path.display()));
        }
    }
    out.sort();
    Ok(out)
}

// ---------------------------------------------------------------------------
// package
// ---------------------------------------------------------------------------

fn copy_dir_all(src: &Path, dst: &Path) -> Result<(), String> {
    let rd = fs::read_dir(src).map_err(|e| format!("读取目录 {} 失败: {e}", src.display()))?;
    fs::create_dir_all(dst).map_err(|e| format!("创建目录 {} 失败: {e}", dst.display()))?;
    for entry in rd {
        let entry = entry.map_err(|e| format!("读取目录 {} 失败: {e}", src.display()))?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let meta = fs::metadata(&from).map_err(|e| format!("读取 {} 失败: {e}", from.display()))?;
        if meta.is_dir() {
            copy_dir_all(&from, &to)?;
        } else if meta.is_file() {
            fs::copy(&from, &to)
                .map_err(|e| format!("复制 {} -> {} 失败: {e}", from.display(), to.display()))?;
        } else {
            return Err(format!("不支持的文件类型: {}", from.display()));
        }
    }
    Ok(())
}

fn copy_file(from: &Path, to: &Path, what: &str) -> Result<u64, String> {
    if !from.is_file() {
        return Err(format!("缺少{what}: {}", from.display()));
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建目录 {} 失败: {e}", parent.display()))?;
    }
    fs::copy(from, to)
        .map_err(|e| format!("复制 {} -> {} 失败: {e}", from.display(), to.display()))?;
    Ok(fs::metadata(to)
        .map_err(|e| format!("读取 {} 失败: {e}", to.display()))?
        .len())
}

/// Extract the executable names from `Exec=` lines of a .desktop file. NSH
/// writes `Exec=RE4xSDEnhance` for app name "RE4x SD Enhance"; quoted first
/// arguments and trailing field codes/arguments are tolerated.
fn linux_exec_names_from_desktop_text(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(exec) = line.strip_prefix("Exec=") else {
            continue;
        };
        let exec = exec.trim();
        let token = if let Some(rest) = exec.strip_prefix('"') {
            rest.split('"').next().unwrap_or("")
        } else if let Some(rest) = exec.strip_prefix('\'') {
            rest.split('\'').next().unwrap_or("")
        } else {
            exec.split_whitespace().next().unwrap_or("")
        };
        let token = token.trim();
        if token.is_empty() || token.contains('/') || token.contains('\\') {
            continue;
        }
        if !out.iter().any(|n| n == token) {
            out.push(token.to_string());
        }
    }
    out
}

fn linux_desktop_exec_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let Ok(rd) = fs::read_dir(dir) else {
        return names;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.is_file()
            || !p
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("desktop"))
        {
            continue;
        }
        let Ok(text) = fs::read_to_string(&p) else {
            continue;
        };
        for name in linux_exec_names_from_desktop_text(&text) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// Candidate Linux main-program file names in priority order: NSH's measured
/// whitespace-stripped name, any `.desktop` Exec= name (fallback if NSH's
/// sanitizing ever changes beyond whitespace), then the display/app name
/// unchanged for compatibility with docs-era/old fixtures. Never renames NSH
/// output; it only locates the existing executable.
fn linux_main_program_candidates(app_name: &str, desktop_execs: &[String]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut push = |name: String| {
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    };
    push(strip_whitespace_name(app_name));
    for exec in desktop_execs {
        push(exec.clone());
    }
    push(app_name.to_string());
    names
}

/// Locate the existing Linux main executable inside a NSH package directory
/// (also an extracted release root). The file is returned under its real NSH
/// name; the app display name and directory name are not changed.
fn find_linux_main_program(dir: &Path, app_name: &str) -> Option<PathBuf> {
    let desktop = linux_desktop_exec_names(dir);
    for name in linux_main_program_candidates(app_name, &desktop) {
        let candidate = dir.join(&name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Whether `dir` is a packaged NSH app directory for `target`: Windows has
/// `<Name>/<Name>.exe`, Linux has the whitespace-stripped executable such as
/// `RE4xSDEnhance` (or a `.desktop` Exec= fallback); both carry `nsh/`.
/// The target matters: Linux output must never be mistaken for Windows output.
fn is_package_dir(dir: &Path, app_name: &str, target: Target) -> bool {
    if !dir.is_dir() || !dir.join("nsh").is_dir() {
        return false;
    }
    match target {
        Target::Windows => {
            let Ok(rd) = fs::read_dir(dir) else {
                return false;
            };
            rd.flatten().any(|entry| {
                let p = entry.path();
                p.is_file()
                    && p.extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            })
        }
        Target::Linux => find_linux_main_program(dir, app_name).is_some(),
    }
}

fn locate_package_dir(nsh_out: &Path, app_name: &str, target: Target) -> Result<PathBuf, String> {
    let hint = format!(
        "请先不带 --skip-build 运行 xtask package --target {}",
        target.name()
    );
    if !nsh_out.is_dir() {
        return Err(format!(
            "没有 NSH 输出目录 {}（{} 目标）；{hint}",
            nsh_out.display(),
            target.name()
        ));
    }
    let expected = nsh_out.join(app_name);
    if is_package_dir(&expected, app_name, target) {
        return Ok(expected);
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    let rd =
        fs::read_dir(nsh_out).map_err(|e| format!("读取目录 {} 失败: {e}", nsh_out.display()))?;
    for entry in rd {
        let entry = entry.map_err(|e| format!("读取目录 {} 失败: {e}", nsh_out.display()))?;
        let p = entry.path();
        if p.is_dir() && is_package_dir(&p, app_name, target) {
            candidates.push(p);
        }
    }
    let shape = match target {
        Target::Windows => format!(
            "应包含 {} 和 nsh 子目录",
            target.main_program_name(app_name)
        ),
        Target::Linux => format!(
            "应包含可执行文件 {}（或 .desktop Exec= 指向的可执行文件）和 nsh 子目录",
            target.main_program_name(app_name)
        ),
    };
    match candidates.len() {
        1 => Ok(candidates.remove(0)),
        0 => Err(format!(
            "{} 中没有找到 {} 的 NSH 应用目录（{shape}）；{hint}",
            nsh_out.display(),
            target.name()
        )),
        _ => Err(format!(
            "{} 中找到多个候选应用目录（{}）: {}",
            nsh_out.display(),
            target.name(),
            candidates
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn write_release_zip(stage_dir: &Path, top_name: &str, zip_path: &Path) -> Result<usize, String> {
    let files = walk_files(stage_dir, "")?;
    let file =
        File::create(zip_path).map_err(|e| format!("创建 {} 失败: {e}", zip_path.display()))?;
    let mut zip = ZipWriter::new(BufWriter::new(file));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for rel in &files {
        let name = format!("{top_name}/{rel}");
        zip.start_file(name.clone(), options)
            .map_err(|e| format!("zip: 无法添加条目 {name}: {e}"))?;
        let src_path = stage_dir.join(rel);
        let mut src =
            File::open(&src_path).map_err(|e| format!("打开 {} 失败: {e}", src_path.display()))?;
        io::copy(&mut src, &mut zip).map_err(|e| format!("zip: 写入条目 {name} 失败: {e}"))?;
    }
    let mut inner = zip
        .finish()
        .map_err(|e| format!("zip: 完成 {} 失败: {e}", zip_path.display()))?;
    inner
        .flush()
        .map_err(|e| format!("zip: 刷新 {} 失败: {e}", zip_path.display()))?;
    Ok(files.len())
}

fn verify_release_zip(zip_path: &Path, stage_dir: &Path, top_name: &str) -> Result<(), String> {
    let expected: Vec<String> = walk_files(stage_dir, "")?
        .into_iter()
        .map(|rel| format!("{top_name}/{rel}"))
        .collect();
    let file =
        File::open(zip_path).map_err(|e| format!("打开 {} 失败: {e}", zip_path.display()))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| format!("无法作为 zip 打开 {}: {e}", zip_path.display()))?;
    let mut names: Vec<String> = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| format!("读取 zip 条目 #{i} 失败: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        names.push(
            entry
                .name()
                .map_err(|e| format!("zip 条目 #{i} 文件名无效: {e}"))?
                .to_string(),
        );
    }
    let prefix = format!("{top_name}/");
    for name in &names {
        if !name.starts_with(&prefix) {
            return Err(format!("zip 条目不在顶层目录 {top_name}/ 下: {name}"));
        }
        if name.contains('\\') {
            return Err(format!("zip 条目使用了反斜杠: {name}"));
        }
        if name
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..")
        {
            return Err(format!("zip 条目路径含空段、. 或 ..: {name}"));
        }
    }
    let mut got_sorted = names.clone();
    got_sorted.sort();
    let mut want_sorted = expected.clone();
    want_sorted.sort();
    if got_sorted != want_sorted {
        let missing: Vec<&String> = want_sorted
            .iter()
            .filter(|w| !got_sorted.contains(w))
            .collect();
        let extra: Vec<&String> = got_sorted
            .iter()
            .filter(|g| !want_sorted.contains(g))
            .collect();
        return Err(format!(
            "zip 条目与组装目录不一致：期望 {} 个，实际 {} 个；缺少 {:?}；多出 {:?}",
            want_sorted.len(),
            got_sorted.len(),
            missing,
            extra
        ));
    }
    let mut by_top: BTreeMap<String, usize> = BTreeMap::new();
    let mut total_uncompressed: u64 = 0;
    for name in &got_sorted {
        let rest = &name[prefix.len()..];
        let top = rest.split('/').next().unwrap_or(rest).to_string();
        *by_top.entry(top).or_insert(0) += 1;
    }
    for rel in walk_files(stage_dir, "")? {
        total_uncompressed += fs::metadata(stage_dir.join(&rel))
            .map_err(|e| format!("读取 {} 失败: {e}", rel))?
            .len();
    }
    println!(
        "[zip] 校验通过: {} 个文件条目，全部位于 {top_name}/ 下，未压缩合计 {} 字节",
        got_sorted.len(),
        total_uncompressed
    );
    for (top, count) in &by_top {
        println!("  {top:<40} {count} 个文件");
    }
    Ok(())
}

/// Mode bits stored in the Linux tar.gz, normalized to a fixed policy instead of
/// inheriting the staged file's own mode. WSL DrvFS reports 0777 for every file,
/// so preserving the raw mode leaked world-writable execute bits onto README,
/// LICENSE, models, nsh/, etc. The release-root main program and the runtime
/// `tools/ffmpeg` get 0755 so a Linux extraction can launch them directly; every
/// other regular release file gets 0644 (no execute bits, including documents).
/// Windows ships a zip (which carries no Unix mode) and never calls this.
fn archive_mode(rel: &str, main_exe_name: &str) -> u32 {
    if rel == main_exe_name || rel == "tools/ffmpeg" {
        0o755
    } else {
        0o644
    }
}

fn write_release_targz(
    stage_dir: &Path,
    top_name: &str,
    archive_path: &Path,
    main_exe_name: &str,
) -> Result<usize, String> {
    let files = walk_files(stage_dir, "")?;
    let file = File::create(archive_path)
        .map_err(|e| format!("创建 {} 失败: {e}", archive_path.display()))?;
    let encoder = GzEncoder::new(BufWriter::new(file), Compression::default());
    let mut builder = TarBuilder::new(encoder);
    for rel in &files {
        let src_path = stage_dir.join(rel);
        let meta = fs::metadata(&src_path)
            .map_err(|e| format!("读取 {} 失败: {e}", src_path.display()))?;
        let name = format!("{top_name}/{rel}");
        let mut header = TarHeader::new_gnu();
        header.set_entry_type(EntryType::Regular);
        header.set_size(meta.len());
        header.set_mode(archive_mode(rel, main_exe_name));
        header.set_mtime(0);
        header.set_uid(0);
        header.set_gid(0);
        let mut src =
            File::open(&src_path).map_err(|e| format!("打开 {} 失败: {e}", src_path.display()))?;
        builder
            .append_data(&mut header, Path::new(&name), &mut src)
            .map_err(|e| format!("tar.gz: 写入条目 {name} 失败: {e}"))?;
    }
    let encoder = builder
        .into_inner()
        .map_err(|e| format!("tar.gz: 完成 {} 失败: {e}", archive_path.display()))?;
    let inner = encoder
        .finish()
        .map_err(|e| format!("tar.gz: 压缩 {} 失败: {e}", archive_path.display()))?;
    let mut writer = inner
        .into_inner()
        .map_err(|e| format!("tar.gz: 刷新 {} 失败: {e}", archive_path.display()))?;
    writer
        .flush()
        .map_err(|e| format!("tar.gz: 刷新 {} 失败: {e}", archive_path.display()))?;
    Ok(files.len())
}

fn verify_release_targz(
    archive_path: &Path,
    stage_dir: &Path,
    top_name: &str,
) -> Result<(), String> {
    let expected: Vec<String> = walk_files(stage_dir, "")?
        .into_iter()
        .map(|rel| format!("{top_name}/{rel}"))
        .collect();
    let file = File::open(archive_path)
        .map_err(|e| format!("打开 {} 失败: {e}", archive_path.display()))?;
    let decoder = GzDecoder::new(file);
    let mut archive = TarArchive::new(decoder);
    let mut names: Vec<String> = Vec::new();
    let entries = archive
        .entries()
        .map_err(|e| format!("无法读取 tar.gz {}: {e}", archive_path.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("读取 tar.gz 条目失败: {e}"))?;
        let raw = entry.path_bytes().to_vec();
        let name = String::from_utf8(raw).map_err(|_| "tar.gz 条目名不是 UTF-8".to_string())?;
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            continue;
        }
        if !kind.is_file() {
            return Err(format!(
                "tar.gz 条目不是普通文件（拒绝链接/特殊文件）: {name}"
            ));
        }
        validate_archive_entry_name(&name).map_err(|e| format!("tar.gz {e}"))?;
        names.push(name);
    }
    let prefix = format!("{top_name}/");
    for name in &names {
        if !name.starts_with(&prefix) {
            return Err(format!("tar.gz 条目不在顶层目录 {top_name}/ 下: {name}"));
        }
    }
    let mut got_sorted = names.clone();
    got_sorted.sort();
    let mut want_sorted = expected.clone();
    want_sorted.sort();
    if got_sorted != want_sorted {
        let missing: Vec<&String> = want_sorted
            .iter()
            .filter(|w| !got_sorted.contains(w))
            .collect();
        let extra: Vec<&String> = got_sorted
            .iter()
            .filter(|g| !want_sorted.contains(g))
            .collect();
        return Err(format!(
            "tar.gz 条目与组装目录不一致：期望 {} 个，实际 {} 个；缺少 {:?}；多出 {:?}",
            want_sorted.len(),
            got_sorted.len(),
            missing,
            extra
        ));
    }
    let mut by_top: BTreeMap<String, usize> = BTreeMap::new();
    let mut total_uncompressed: u64 = 0;
    for name in &got_sorted {
        let rest = &name[prefix.len()..];
        let top = rest.split('/').next().unwrap_or(rest).to_string();
        *by_top.entry(top).or_insert(0) += 1;
    }
    for rel in walk_files(stage_dir, "")? {
        total_uncompressed += fs::metadata(stage_dir.join(&rel))
            .map_err(|e| format!("读取 {} 失败: {e}", rel))?
            .len();
    }
    println!(
        "[tar.gz] 校验通过: {} 个文件条目，全部位于 {top_name}/ 下，未压缩合计 {} 字节",
        got_sorted.len(),
        total_uncompressed
    );
    for (top, count) in &by_top {
        println!("  {top:<40} {count} 个文件");
    }
    Ok(())
}

fn print_release_manifest(stage_dir: &Path, tool_facts: &[FileFact]) -> Result<(), String> {
    let files = walk_files(stage_dir, "")?;
    let mut total_files = 0usize;
    let mut total_bytes: u64 = 0;
    let mut nsh_files = 0usize;
    let mut nsh_bytes: u64 = 0;
    let mut lines: Vec<String> = Vec::new();
    for rel in &files {
        let full = stage_dir.join(rel);
        let size = fs::metadata(&full)
            .map_err(|e| format!("读取 {} 失败: {e}", full.display()))?
            .len();
        total_files += 1;
        total_bytes += size;
        if rel.starts_with("nsh/") {
            nsh_files += 1;
            nsh_bytes += size;
            continue;
        }
        let hash = match tool_facts.iter().find(|f| f.rel == *rel) {
            Some(f) => f.sha256.clone(),
            None => sha256_file(&full)?,
        };
        lines.push(format!("  {rel:<48} {size:>13} 字节  sha256 {hash}"));
    }
    println!(
        "[manifest] {}  ({} 个文件, {} 字节, {:.1} MB)",
        stage_dir.display(),
        total_files,
        total_bytes,
        total_bytes as f64 / 1_048_576.0
    );
    for l in &lines {
        println!("{l}");
    }
    println!(
        "  {:<48} {:>13} 字节  ({} 个文件)",
        "nsh/...", nsh_bytes, nsh_files
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// optional size-extreme runner / resources / executable compression
// ---------------------------------------------------------------------------

/// Build the same app crate with only `js,webp`, using NSH's generated release
/// workspace. This is deliberately opt-in: the feature list is an application
/// contract (local images only, no network or SVG, no GPU shader views).
fn build_extreme_runner(root: &Path) -> Result<PathBuf, String> {
    let manifest = root.join("app/.nsh/rust-describe/Cargo.toml");
    if !manifest.is_file() {
        return Err(format!(
            "缺少 NSH 生成的 release 工作区 {}；请先运行完整 xtask package",
            manifest.display()
        ));
    }
    let cargo = env::var_os("CARGO")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "cargo".into());
    let target_dir = root.join("app").join("target");
    println!(
        "[extreme] 构建本地专用 runner: {EXTREME_RUNNER_CRATE} --no-default-features --features {EXTREME_RUNNER_FEATURES}"
    );
    let status = Command::new(&cargo)
        .arg("build")
        .arg("--locked")
        .arg("--manifest-path")
        .arg(&manifest)
        .arg("-p")
        .arg(EXTREME_RUNNER_CRATE)
        .arg("--no-default-features")
        .arg("--features")
        .arg(EXTREME_RUNNER_FEATURES)
        .arg("--profile")
        .arg("runner")
        .current_dir(root)
        .env("CARGO_TARGET_DIR", &target_dir)
        .env("CARGO_PROFILE_RUNNER_PANIC", "abort")
        .env("CARGO_PROFILE_RUNNER_OPT_LEVEL", "z")
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|e| format!("无法运行 cargo 构建精简 runner: {e}"))?;
    if !status.success() {
        return Err(format!("精简 runner 的 cargo build 失败（{status}）"));
    }
    let runner = root.join(EXTREME_RUNNER_REL);
    if !runner.is_file() {
        return Err(format!(
            "精简 runner 构建成功但没有产物: {}",
            runner.display()
        ));
    }
    Ok(runner)
}

#[cfg(windows)]
struct WinResource {
    kind: u16,
    name: u16,
    lang: u16,
    data: Vec<u8>,
}

#[cfg(windows)]
unsafe extern "system" fn collect_resource_names(
    _module: windows_sys::Win32::Foundation::HMODULE,
    _kind: *const u16,
    name: *const u16,
    param: isize,
) -> i32 {
    let out = unsafe { &mut *(param as *mut Vec<u16>) };
    if (name as usize) >> 16 == 0 {
        out.push(name as usize as u16);
        1
    } else {
        0
    }
}

#[cfg(windows)]
unsafe extern "system" fn collect_resource_languages(
    _module: windows_sys::Win32::Foundation::HMODULE,
    _kind: *const u16,
    _name: *const u16,
    lang: u16,
    param: isize,
) -> i32 {
    let out = unsafe { &mut *(param as *mut Vec<u16>) };
    out.push(lang);
    1
}

/// Keep NSH's packaged icon, version and manifest when replacing its runner
/// with the --extreme build. All four resource types are copied from NSH's
/// untouched package output. Windows only; the app is Windows-only too.
#[cfg(windows)]
fn copy_windows_resources(donor: &Path, target: &Path) -> Result<usize, String> {
    use std::os::windows::ffi::OsStrExt as _;
    use std::ptr;
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{
        BeginUpdateResourceW, EndUpdateResourceW, EnumResourceLanguagesW, EnumResourceNamesW,
        FindResourceExW, LoadLibraryExW, LoadResource, LockResource, SizeofResource,
        UpdateResourceW,
    };
    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }
    let path = wide(donor);
    // LOAD_LIBRARY_AS_DATAFILE: map as resource-only data (not executable).
    let module = unsafe { LoadLibraryExW(path.as_ptr(), ptr::null_mut(), 0x2) };
    if module.is_null() {
        return Err(format!(
            "无法以资源方式打开标准发行 exe {}: {}",
            donor.display(),
            io::Error::last_os_error()
        ));
    }
    let mut resources: Vec<WinResource> = Vec::new();
    let result = (|| -> Result<(), String> {
        // RT_ICON, RT_GROUP_ICON, RT_VERSION, RT_MANIFEST: exactly the
        // resources NSH writes into a packaged Windows runner.
        for kind in [3u16, 14, 16, 24] {
            let mut names: Vec<u16> = Vec::new();
            let ok = unsafe {
                EnumResourceNamesW(
                    module,
                    kind as usize as *const u16,
                    Some(collect_resource_names),
                    &mut names as *mut _ as isize,
                )
            };
            if ok == 0 {
                return Err(format!(
                    "枚举 exe 资源类型 {kind} 失败: {}",
                    io::Error::last_os_error()
                ));
            }
            if names.is_empty() {
                return Err(format!("标准 exe 缺少资源类型 {kind}"));
            }
            for name in names {
                let mut langs: Vec<u16> = Vec::new();
                let ok = unsafe {
                    EnumResourceLanguagesW(
                        module,
                        kind as usize as *const u16,
                        name as usize as *const u16,
                        Some(collect_resource_languages),
                        &mut langs as *mut _ as isize,
                    )
                };
                if ok == 0 || langs.is_empty() {
                    return Err(format!("枚举资源 {kind}/{name} 语言失败"));
                }
                for lang in langs {
                    let info = unsafe {
                        FindResourceExW(
                            module,
                            kind as usize as *const u16,
                            name as usize as *const u16,
                            lang,
                        )
                    };
                    if info.is_null() {
                        return Err(format!("找不到资源 {kind}/{name}/{lang}"));
                    }
                    let size = unsafe { SizeofResource(module, info) };
                    let loaded = unsafe { LoadResource(module, info) };
                    let data = unsafe { LockResource(loaded) };
                    if loaded.is_null() || data.is_null() {
                        return Err(format!("读取资源 {kind}/{name}/{lang} 失败"));
                    }
                    let bytes =
                        unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size as usize) }
                            .to_vec();
                    resources.push(WinResource {
                        kind,
                        name,
                        lang,
                        data: bytes,
                    });
                }
            }
        }
        Ok(())
    })();
    unsafe {
        FreeLibrary(module);
    }
    result?;
    let count = resources.len();
    let path = wide(target);
    // Start from an empty resource table: the raw lean runner's defaults are
    // replaced by the complete standard package's icon/version/manifest.
    let update = unsafe { BeginUpdateResourceW(path.as_ptr(), 1) };
    if update.is_null() {
        return Err(format!(
            "无法更新 {} 的资源: {}",
            target.display(),
            io::Error::last_os_error()
        ));
    }
    let mut failure: Option<io::Error> = None;
    for r in &resources {
        let ok = unsafe {
            UpdateResourceW(
                update,
                r.kind as usize as *const u16,
                r.name as usize as *const u16,
                r.lang,
                r.data.as_ptr().cast(),
                r.data.len() as u32,
            )
        };
        if ok == 0 {
            failure = Some(io::Error::last_os_error());
            break;
        }
    }
    let ended = unsafe { EndUpdateResourceW(update, if failure.is_some() { 1 } else { 0 }) } != 0;
    if let Some(error) = failure {
        return Err(format!("复制 exe 资源失败: {error}"));
    }
    if !ended {
        return Err(format!("提交 exe 资源失败: {}", io::Error::last_os_error()));
    }
    Ok(count)
}

#[cfg(not(windows))]
fn copy_windows_resources(_donor: &Path, _target: &Path) -> Result<usize, String> {
    Err("--extreme 仅支持 Windows".to_string())
}

/// Compress the staged exe with an explicitly supplied UPX. Keep the original
/// on any failure; test the packed copy and its size before replacing it.
fn compress_exe_with_upx(exe: &Path, release_dir: &Path, upx: &Path) -> Result<(), String> {
    if !upx.is_file() {
        return Err(format!("--upx 指定的压缩器不存在: {}", upx.display()));
    }
    let before = fs::metadata(exe)
        .map_err(|e| format!("读取 {} 失败: {e}", exe.display()))?
        .len();
    let pid = std::process::id();
    let temp = release_dir.join(format!(".re4x-upx-{pid}.exe"));
    let backup = release_dir.join(format!(".re4x-upx-backup-{pid}.exe"));
    let _ = fs::remove_file(&temp);
    let _ = fs::remove_file(&backup);
    println!("[upx] {}", upx.display());
    let status = Command::new(upx)
        .args(UPX_ARGS)
        .arg(&temp)
        .arg(exe)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|e| format!("无法运行 UPX {}: {e}", upx.display()))?;
    if !status.success() {
        let _ = fs::remove_file(&temp);
        return Err(format!("UPX 压缩失败（{status}），保留未压缩 exe"));
    }
    let tested = Command::new(upx)
        .arg("-t")
        .arg(&temp)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|e| format!("无法运行 UPX 自检: {e}"))?;
    if !tested.success() {
        let _ = fs::remove_file(&temp);
        return Err("UPX 自检失败，保留未压缩 exe".to_string());
    }
    let after = fs::metadata(&temp)
        .map_err(|e| format!("读取 UPX 输出失败: {e}"))?
        .len();
    if after >= before {
        let _ = fs::remove_file(&temp);
        println!("[upx] 无收益（{before} → {after} B），保留未压缩 exe");
        return Ok(());
    }
    fs::rename(exe, &backup).map_err(|e| format!("无法暂存未压缩 exe: {e}"))?;
    if let Err(error) = fs::rename(&temp, exe) {
        let _ = fs::rename(&backup, exe);
        let _ = fs::remove_file(&temp);
        return Err(format!("替换压缩 exe 失败，已恢复原 exe: {error}"));
    }
    let _ = fs::remove_file(&backup);
    println!(
        "[upx] {before} → {after} B（{:.1}%）；自检通过",
        100.0 * after as f64 / before as f64
    );
    Ok(())
}

fn cmd_package(root: &Path, args: &[String]) -> Result<i32, String> {
    let mut skip_build = false;
    let mut extreme = false;
    let mut upx: Option<PathBuf> = None;
    let mut target_arg: Option<String> = None;
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "--skip-build" => skip_build = true,
            "--extreme" => extreme = true,
            "--upx" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| "--upx 需要一个 upx.exe 路径".to_string())?;
                upx = Some(PathBuf::from(value));
                i += 1;
            }
            "--target" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| "--target 需要 windows 或 linux".to_string())?;
                target_arg = Some(value.clone());
                i += 1;
            }
            _ if a.starts_with("--upx=") => upx = Some(PathBuf::from(&a[6..])),
            _ if a.starts_with("--target=") => target_arg = Some(a[9..].to_string()),
            other => {
                return Err(format!(
                    "未知的 package 参数: {other}（用法: xtask package [--target windows|linux] [--skip-build] [--extreme] [--upx <upx.exe>]）"
                ));
            }
        }
        i += 1;
    }
    let target = match target_arg.as_deref() {
        Some(raw) => Target::parse(raw)?,
        None => Target::host_default()?,
    };
    if extreme && skip_build {
        return Err("--extreme 需要完整构建，不能与 --skip-build 同用".to_string());
    }
    if target == Target::Linux && extreme {
        return Err(
            "--extreme 仅支持 Windows 目标（Linux 不使用 Windows 精简 runner）".to_string(),
        );
    }
    if target == Target::Linux && upx.is_some() {
        return Err("--upx 仅支持 Windows 目标（Linux 归档不是 PE 可执行文件）".to_string());
    }
    if let Some(p) = &upx {
        if p.as_os_str().is_empty() {
            return Err("--upx 路径不能为空".to_string());
        }
    }
    if !skip_build {
        match target {
            Target::Linux if !cfg!(target_os = "linux") => {
                return Err("Linux 包必须由 Linux 宿主上的 nsh package 生成（当前宿主不是 Linux）；请在 Linux/WSL 运行，或在已有 Linux NSH 输出（release/.nsh-out-linux）时用 --skip-build 组装".to_string());
            }
            Target::Windows if !cfg!(target_os = "windows") => {
                return Err("Windows 包必须由 Windows 宿主上的 nsh package 生成（当前宿主不是 Windows）；请用 --skip-build 复用已有 Windows NSH 输出（release/.nsh-out）".to_string());
            }
            _ => {}
        }
    }
    let (value, _) = read_nsh_json(root)?;
    let meta = meta_from_value(&value)?;
    validate_version(&meta.version)?;
    let arch = env::consts::ARCH;
    let release_dir = root.join("release");
    fs::create_dir_all(&release_dir)
        .map_err(|e| format!("创建 {} 失败: {e}", release_dir.display()))?;
    let top_name = target.release_top(&meta.version, arch);
    let stage_dir = release_dir.join(&top_name);
    let archive_path = target.archive_path(root, &meta.version, arch);
    let nsh_out = root.join(target.nsh_out_rel());

    if skip_build {
        println!(
            "[package] --skip-build: 复用已有 NSH 输出 {}（target {}）",
            nsh_out.display(),
            target.name()
        );
    } else {
        let nsh = resolve_nsh()?;
        if nsh_out.exists() {
            fs::remove_dir_all(&nsh_out)
                .map_err(|e| format!("清理旧输出 {} 失败: {e}", nsh_out.display()))?;
        }
        let nsh_args: Vec<String> = vec![
            "package".to_string(),
            APP_DIR.to_string(),
            "--target".to_string(),
            target.name().to_string(),
            "--out".to_string(),
            nsh_out.display().to_string(),
        ];
        let envs: &[(&str, &str)] = match target {
            Target::Windows => &RUNNER_PROFILE_ENV,
            Target::Linux => &[],
        };
        let code = run_nsh_with_env(&nsh, root, &nsh_args, envs)?;
        if code != 0 {
            eprintln!(
                "[package] nsh package --target {} 失败（退出码 {code}），未组装发行包",
                target.name()
            );
            return Ok(code);
        }
    }

    let pkg_dir = locate_package_dir(&nsh_out, &meta.name, target)?;
    println!(
        "[package] NSH 应用目录（{}）: {}",
        target.name(),
        pkg_dir.display()
    );
    let expected_main = target.main_program_name(&meta.name);
    let standard_program = match target {
        Target::Windows => {
            let p = pkg_dir.join(&expected_main);
            if !p.is_file() {
                return Err(format!("NSH 应用目录缺少主程序: {}", p.display()));
            }
            p
        }
        Target::Linux => find_linux_main_program(&pkg_dir, &meta.name).ok_or_else(|| {
            format!(
                "NSH 应用目录缺少 Linux 主程序（期望 {} 或 .desktop Exec= 指向的可执行文件）: {}",
                expected_main,
                pkg_dir.display()
            )
        })?,
    };
    let main_name = standard_program
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("主程序文件名不是 UTF-8: {}", standard_program.display()))?
        .to_string();
    println!(
        "[package] 主程序（target {}）: {}",
        target.name(),
        standard_program.display()
    );
    let lean_runner = if extreme {
        Some(build_extreme_runner(root)?)
    } else {
        None
    };
    if let Ok(app_json) = fs::read_to_string(pkg_dir.join("nsh").join("app.json")) {
        if let Ok(v) = serde_json::from_str::<Value>(&app_json) {
            if let Some(ver) = v.get("version").and_then(Value::as_str) {
                if ver != meta.version {
                    eprintln!(
                        "[package] warning: NSH 输出内 nsh/app.json 的版本为 {ver}，与 app/nsh.json 的 {} 不一致（可能复用了旧构建；去掉 --skip-build 重新生成）",
                        meta.version
                    );
                }
            }
        }
    }

    // Select and verify only this target's tools baseline entries before copying anything.
    let baseline = load_baseline(root)?;
    let selected = select_target_baseline(target, &baseline)?;
    let ignored = baseline.len().saturating_sub(selected.len());
    if ignored > 0 {
        println!(
            "[package] target {} 只校验/收集自身 tools 条目；基线中其他目标的 {ignored} 项已忽略",
            target.name()
        );
    }
    let source_facts = verify_source_tools(root, &selected)?;
    println!(
        "[package] 源 tools 基线校验通过（{} 个文件，target {}）",
        source_facts.len(),
        target.name()
    );

    if stage_dir.exists() {
        fs::remove_dir_all(&stage_dir)
            .map_err(|e| format!("清理旧发行目录 {} 失败: {e}", stage_dir.display()))?;
    }
    copy_dir_all(&pkg_dir, &stage_dir)?;

    // Drop the shader compiler NSH carries on Windows; RE4x never mounts a shader.
    if target == Target::Windows {
        for name in UNUSED_NSH_RUNTIME_FILES {
            let path = stage_dir.join(name);
            if path.is_file() {
                fs::remove_file(&path).map_err(|e| {
                    format!("剔除未使用的 NSH 运行时文件 {} 失败: {e}", path.display())
                })?;
                println!("[package] 剔除本应用不用的 NSH 运行时文件: {name}");
            }
        }
    }

    if let Some(raw) = &lean_runner {
        let stage_exe = stage_dir.join(format!("{}.exe", meta.name));
        let standard_bytes = fs::metadata(&standard_program)
            .map_err(|e| format!("读取标准 exe 大小失败: {e}"))?
            .len();
        fs::copy(raw, &stage_exe).map_err(|e| format!("替换为精简 runner 失败: {e}"))?;
        let resources = copy_windows_resources(&standard_program, &stage_exe)?;
        let lean_bytes = fs::metadata(&stage_exe)
            .map_err(|e| format!("读取精简 exe 大小失败: {e}"))?
            .len();
        println!(
            "[extreme] runner 特性仅 {EXTREME_RUNNER_FEATURES}；icon/version/manifest 资源 {resources} 项；{standard_bytes} → {lean_bytes} B"
        );
    }

    let stage_tools = stage_dir.join("tools");
    fs::create_dir_all(&stage_tools)
        .map_err(|e| format!("创建 {} 失败: {e}", stage_tools.display()))?;
    let tools_root = root.join("tools");
    for (source_under_tools, release_under_tools) in target.runtime_tools() {
        copy_file(
            &tools_root.join(source_under_tools),
            &stage_tools.join(release_under_tools),
            "运行时工具",
        )?;
    }
    let models_src = tools_root.join("models");
    if !models_src.is_dir() {
        return Err(format!("缺少模型目录: {}", models_src.display()));
    }
    copy_dir_all(&models_src, &stage_tools.join("models"))?;

    for name in DOCS_REQUIRED {
        copy_file(&root.join(name), &stage_dir.join(name), "发行文档")?;
    }
    for name in DOCS_OPTIONAL {
        if root.join(name).is_file() {
            copy_file(&root.join(name), &stage_dir.join(name), "可选发行文档")?;
        } else {
            println!("[package] 跳过可选文档（不存在）: {name}");
        }
    }
    let docs_src = root.join(DOCS_DIR);
    if docs_src.is_dir() {
        copy_dir_all(&docs_src, &stage_dir.join(DOCS_DIR))?;
    } else {
        println!("[package] 跳过可选文档目录（不存在）: {DOCS_DIR}/");
    }

    // Extra files under tools/ (for example user-added models) are copied
    // verbatim but are not covered by the baseline: report them.
    let stage_tools_files = walk_files(&stage_tools, "tools")?;
    for rel in &stage_tools_files {
        if !selected
            .iter()
            .any(|b| b.release_rel.eq_ignore_ascii_case(rel))
        {
            println!("[package] note: 基线之外的 tools 文件（原样复制）: {rel}");
        }
    }

    // Verify what actually landed in the release directory.
    let staged_facts = verify_staged_tools(&stage_dir, &selected)?;
    println!(
        "[package] 发行目录 tools 基线校验通过（{} 个文件，target {}）",
        staged_facts.len(),
        target.name()
    );

    let release_info = fs::read_to_string(stage_dir.join("RELEASE_INFO.txt")).unwrap_or_default();
    if !release_info.contains(&format!("v{}", meta.version)) {
        eprintln!(
            "[package] warning: RELEASE_INFO.txt 没有提到 v{}，请更新版本与布局说明",
            meta.version
        );
    }

    if let Some(upx) = &upx {
        compress_exe_with_upx(&stage_dir.join(&main_name), &release_dir, upx)?;
    }

    audit_release_tree(target, &stage_dir)?;
    print_release_manifest(&stage_dir, &staged_facts)?;

    let entry_count = match target {
        Target::Windows => {
            let n = write_release_zip(&stage_dir, &top_name, &archive_path)?;
            println!("[zip] 已写入 {n} 个文件条目 -> {}", archive_path.display());
            verify_release_zip(&archive_path, &stage_dir, &top_name)?;
            n
        }
        Target::Linux => {
            let n = write_release_targz(&stage_dir, &top_name, &archive_path, &main_name)?;
            println!(
                "[tar.gz] 已写入 {n} 个文件条目 -> {}",
                archive_path.display()
            );
            verify_release_targz(&archive_path, &stage_dir, &top_name)?;
            n
        }
    };
    let archive_size = fs::metadata(&archive_path)
        .map_err(|e| format!("读取 {} 失败: {e}", archive_path.display()))?
        .len();
    let archive_hash = sha256_file(&archive_path)?;
    println!(
        "[{}] {}  ({} 字节, {:.1} MB, {} 个条目)  sha256 {}",
        target.archive_ext(),
        archive_path.display(),
        archive_size,
        archive_size as f64 / 1_048_576.0,
        entry_count,
        archive_hash
    );
    println!(
        "[package] 完成（target {}）: {}",
        target.name(),
        stage_dir.display()
    );
    Ok(0)
}

// ---------------------------------------------------------------------------
// smoke: extract the target's release archive into a clean temp directory,
// launch its executable with a sanitized PATH, verify it stays alive and
// listens on no TCP port, then stop it (Windows: zip/.exe/netstat; Linux:
// tar.gz/extensionless executable//proc socket inodes).
// ---------------------------------------------------------------------------

fn extract_zip_to(zip_path: &Path, dest: &Path) -> Result<(String, usize), String> {
    let file =
        File::open(zip_path).map_err(|e| format!("打开 {} 失败: {e}", zip_path.display()))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| format!("无法作为 zip 打开 {}: {e}", zip_path.display()))?;
    let mut top_folder: Option<String> = None;
    let mut count = 0usize;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("读取 zip 条目 #{i} 失败: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry
            .name()
            .map_err(|e| format!("zip 条目 #{i} 文件名无效: {e}"))?
            .to_string();
        validate_archive_entry_name(&name)?;
        let first = name.split('/').next().unwrap_or("").to_string();
        match &top_folder {
            None => top_folder = Some(first),
            Some(t) if *t != first => return Err(format!("zip 含多个顶层条目: {t} 与 {first}")),
            _ => {}
        }
        let out_path = dest.join(&name);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("创建目录 {} 失败: {e}", parent.display()))?;
        }
        let mut out = File::create(&out_path)
            .map_err(|e| format!("创建 {} 失败: {e}", out_path.display()))?;
        io::copy(&mut entry, &mut out).map_err(|e| format!("解压 {name} 失败: {e}"))?;
        count += 1;
    }
    let top = top_folder.ok_or_else(|| "zip 中没有任何文件".to_string())?;
    Ok((top, count))
}

fn extract_targz_to(archive_path: &Path, dest: &Path) -> Result<(String, usize), String> {
    let file = File::open(archive_path)
        .map_err(|e| format!("打开 {} 失败: {e}", archive_path.display()))?;
    let decoder = GzDecoder::new(file);
    let mut archive = TarArchive::new(decoder);
    let mut top_folder: Option<String> = None;
    let mut count = 0usize;
    let entries = archive
        .entries()
        .map_err(|e| format!("无法作为 tar.gz 读取 {}: {e}", archive_path.display()))?;
    for (i, entry) in entries.enumerate() {
        let mut entry = entry.map_err(|e| format!("读取 tar.gz 条目 #{i} 失败: {e}"))?;
        let raw = entry.path_bytes().to_vec();
        let name =
            String::from_utf8(raw).map_err(|_| format!("tar.gz 条目 #{i} 文件名不是 UTF-8"))?;
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            continue;
        }
        if !kind.is_file() {
            return Err(format!(
                "tar.gz 条目不是普通文件（拒绝链接/特殊文件）: {name}"
            ));
        }
        validate_archive_entry_name(&name)?;
        let first = name.split('/').next().unwrap_or("").to_string();
        match &top_folder {
            None => top_folder = Some(first),
            Some(t) if *t != first => return Err(format!("tar.gz 含多个顶层条目: {t} 与 {first}")),
            _ => {}
        }
        let out_path = dest.join(&name);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("创建目录 {} 失败: {e}", parent.display()))?;
        }
        let mut out = File::create(&out_path)
            .map_err(|e| format!("创建 {} 失败: {e}", out_path.display()))?;
        io::copy(&mut entry, &mut out).map_err(|e| format!("解压 {name} 失败: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = entry.header().mode().unwrap_or(0o644) & 0o777;
            if mode != 0 {
                fs::set_permissions(&out_path, fs::Permissions::from_mode(mode))
                    .map_err(|e| format!("设置权限 {} 失败: {e}", out_path.display()))?;
            }
        }
        count += 1;
    }
    let top = top_folder.ok_or_else(|| "tar.gz 中没有任何文件".to_string())?;
    Ok((top, count))
}

fn find_release_executable(
    extract_root: &Path,
    app_name: &str,
    target: Target,
) -> Result<PathBuf, String> {
    match target {
        Target::Windows => {
            let expected_name = target.main_program_name(app_name);
            let expected = extract_root.join(&expected_name);
            if expected.is_file() {
                return Ok(expected);
            }
            let rd = fs::read_dir(extract_root)
                .map_err(|e| format!("读取 {} 失败: {e}", extract_root.display()))?;
            let mut exes: Vec<PathBuf> = Vec::new();
            for entry in rd.flatten() {
                let p = entry.path();
                if p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
                    exes.push(p);
                }
            }
            match exes.len() {
                1 => Ok(exes.remove(0)),
                0 => Err(format!("{} 根目录没有找到 .exe", extract_root.display())),
                _ => Err(format!(
                    "{} 根目录有多个 .exe: {}",
                    extract_root.display(),
                    exes.iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            }
        }
        Target::Linux => {
            // Real NSH 0.10.1 names the executable RE4xSDEnhance (whitespace
            // stripped); .desktop Exec= and the display name are fallbacks.
            if let Some(found) = find_linux_main_program(extract_root, app_name) {
                return Ok(found);
            }
            Err(format!(
                "{} 根目录没有找到 Linux 主程序（期望 NSH 实测命名 {} 或 .desktop Exec= 指向的可执行文件）",
                extract_root.display(),
                target.main_program_name(app_name)
            ))
        }
    }
}

#[cfg(windows)]
fn listen_ports_of_pid_windows(pid: u32) -> Result<Vec<String>, String> {
    let output = Command::new("netstat")
        .args(["-ano", "-p", "tcp"])
        .output()
        .map_err(|e| format!("运行 netstat 失败: {e}"))?;
    let text = String::from_utf8_lossy(&output.stdout);
    let pid_text = pid.to_string();
    let mut ports = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        // Proto  Local Address  Foreign Address  State  PID
        if cols.len() >= 5
            && cols[0].starts_with("TCP")
            && cols[3].eq_ignore_ascii_case("LISTENING")
            && cols[4] == pid_text
        {
            ports.push(cols[1].to_string());
        }
    }
    Ok(ports)
}

#[cfg(not(windows))]
fn listen_ports_of_pid_windows(_pid: u32) -> Result<Vec<String>, String> {
    Err("Windows netstat 端口检查只能在 Windows 宿主运行".to_string())
}

/// Pure parser for Linux /proc/net/tcp and /proc/net/tcp6: returns local
/// address:port for LISTEN (state 0A) sockets whose inode belongs to the app.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn listening_ports_from_proc_tcp(text: &str, inodes: &BTreeSet<u32>) -> Vec<String> {
    let mut ports = Vec::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 10 || cols[3] != "0A" {
            continue;
        }
        let Ok(inode) = cols[9].parse::<u32>() else {
            continue;
        };
        if !inodes.contains(&inode) {
            continue;
        }
        let Some((addr_hex, port_hex)) = cols[1].split_once(':') else {
            continue;
        };
        let Ok(port) = u16::from_str_radix(port_hex, 16) else {
            continue;
        };
        let addr = if addr_hex.len() == 8 {
            let raw = u32::from_str_radix(addr_hex, 16).unwrap_or(0);
            let b = raw.to_le_bytes();
            format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3])
        } else {
            addr_hex.to_ascii_uppercase()
        };
        ports.push(format!("{addr}:{port}"));
    }
    ports
}

#[cfg(target_os = "linux")]
fn socket_inodes_of_pid(pid: u32) -> Result<BTreeSet<u32>, String> {
    let dir = format!("/proc/{pid}/fd");
    let rd = fs::read_dir(&dir).map_err(|e| format!("读取 {dir} 失败: {e}"))?;
    let mut inodes = BTreeSet::new();
    for entry in rd.flatten() {
        if let Ok(target) = fs::read_link(entry.path()) {
            if let Some(s) = target.to_str() {
                if let Some(num) = s.strip_prefix("socket:[").and_then(|r| r.strip_suffix(']')) {
                    if let Ok(inode) = num.parse::<u32>() {
                        inodes.insert(inode);
                    }
                }
            }
        }
    }
    Ok(inodes)
}

#[cfg(target_os = "linux")]
fn listen_ports_of_pid_linux(pid: u32) -> Result<Vec<String>, String> {
    let inodes = socket_inodes_of_pid(pid)?;
    let mut ports = Vec::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        match fs::read_to_string(table) {
            Ok(text) => ports.extend(listening_ports_from_proc_tcp(&text, &inodes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("读取 {table} 失败: {e}")),
        }
    }
    ports.sort();
    ports.dedup();
    Ok(ports)
}

#[cfg(not(target_os = "linux"))]
fn listen_ports_of_pid_linux(_pid: u32) -> Result<Vec<String>, String> {
    Err("Linux /proc 端口检查只能在 Linux 宿主运行".to_string())
}

fn listen_ports_of_pid_for_target(target: Target, pid: u32) -> Result<Vec<String>, String> {
    match target {
        Target::Windows => listen_ports_of_pid_windows(pid),
        Target::Linux => listen_ports_of_pid_linux(pid),
    }
}

#[cfg(unix)]
unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

#[cfg(unix)]
const SIGTERM: i32 = 15;
#[cfg(unix)]
const SIGKILL: i32 = 9;

fn stop_smoke_child(
    child: &mut std::process::Child,
    target: Target,
    pid: u32,
) -> Result<std::process::ExitStatus, String> {
    #[cfg(unix)]
    {
        if target == Target::Linux {
            unsafe {
                kill(-(pid as i32), SIGTERM);
            }
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        // Reap any leftover members of the dedicated process group.
                        unsafe {
                            kill(-(pid as i32), SIGKILL);
                        }
                        return Ok(status);
                    }
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    Err(e) => return Err(format!("结束进程 pid={pid} 失败: {e}")),
                }
            }
            unsafe {
                kill(-(pid as i32), SIGKILL);
            }
            return child
                .wait()
                .map_err(|e| format!("结束进程 pid={pid} 失败: {e}"));
        }
    }
    let _ = target;
    let _ = child.kill();
    child
        .wait()
        .map_err(|e| format!("结束进程 pid={pid} 失败: {e}"))
}

fn smoke_once(
    archive_path: &Path,
    smoke_dir: &Path,
    meta: &AppMeta,
    target: Target,
    wait_secs: u64,
) -> Result<(), String> {
    let (top, count) = match target {
        Target::Windows => extract_zip_to(archive_path, smoke_dir)?,
        Target::Linux => extract_targz_to(archive_path, smoke_dir)?,
    };
    let extract_root = smoke_dir.join(&top);
    let kind = if target == Target::Windows {
        "zip"
    } else {
        "tar.gz"
    };
    println!(
        "[smoke] 已解压 {kind} 中的 {count} 个文件到 {}（顶层目录 {top}/）",
        smoke_dir.display()
    );
    let exe = find_release_executable(&extract_root, &meta.name, target)?;

    #[cfg(unix)]
    if target == Target::Linux {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&exe)
            .map_err(|e| format!("读取 {} 元数据失败: {e}", exe.display()))?
            .permissions()
            .mode();
        if mode & 0o111 == 0 {
            return Err(format!(
                "Linux 主程序不可执行（缺少 +x 权限）: {}",
                exe.display()
            ));
        }
    }

    let mut cmd = Command::new(&exe);
    cmd.current_dir(&extract_root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_remove("RE4X_HOME")
        .env_remove("RE4X_ROOT");
    let minimal_path = match target {
        Target::Windows => {
            let system_root = env::var_os("SystemRoot")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
            format!(
                "{};{}",
                system_root.join("System32").display(),
                system_root.display()
            )
        }
        Target::Linux => {
            for name in ["LD_LIBRARY_PATH", "PYTHONPATH", "PYTHONHOME", "NODE_PATH"] {
                cmd.env_remove(name);
            }
            // The app itself must not need a user-installed Python/Node/cargo;
            // /proc is the port check, no netstat is used on Linux.
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                cmd.process_group(0);
            }
            "/usr/bin:/bin".to_string()
        }
    };
    cmd.env("PATH", &minimal_path);
    println!(
        "[smoke] 启动 {}（target {}；cwd {}；子进程 PATH: {}；移除 RE4X_HOME/RE4X_ROOT）",
        exe.display(),
        target.name(),
        extract_root.display(),
        minimal_path
    );
    if target == Target::Linux {
        println!(
            "[smoke] Linux 干净环境: PATH 仅 /usr/bin:/bin；移除 LD_LIBRARY_PATH/PYTHONPATH/PYTHONHOME/NODE_PATH；端口检查使用 /proc（非 netstat）"
        );
    }
    let mut child = cmd.spawn().map_err(|e| {
        let hint = if target == Target::Linux && !cfg!(target_os = "linux") {
            "（Linux 可执行文件必须在 Linux 宿主上运行；请到 Linux/WSL 做 Linux 冒烟）"
        } else if target == Target::Linux {
            "（请确认解压出的主程序是可执行的 Linux 二进制，且宿主具备所需库）"
        } else {
            ""
        };
        format!("无法启动 {}: {e}{hint}", exe.display())
    })?;
    let pid = child.id();
    let deadline = Instant::now() + Duration::from_secs(wait_secs);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Err(format!(
                    "应用进程 pid={pid} 在 {wait_secs}s 观察期内提前退出（{status}），冒烟失败"
                ));
            }
            Ok(None) => {}
            Err(e) => {
                let _ = stop_smoke_child(&mut child, target, pid);
                return Err(format!("等待 pid={pid} 失败: {e}"));
            }
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    println!("[smoke] 进程 pid={pid} 在 {wait_secs}s 观察期后仍在运行");

    let mut listening: Vec<String> = Vec::new();
    match listen_ports_of_pid_for_target(target, pid) {
        Ok(ports) => listening = ports,
        Err(e) => eprintln!("[smoke] note: 未能检查监听端口: {e}"),
    }

    let log_path = extract_root.join("logs").join("sd-enhance.log");
    let log_info = if log_path.is_file() {
        let len = fs::metadata(&log_path).map(|m| m.len()).unwrap_or(0);
        format!("{}（{len} 字节）", log_path.display())
    } else {
        format!("未生成（可选）: {}", log_path.display())
    };

    let wait_result = stop_smoke_child(&mut child, target, pid)?;
    println!("[smoke] 已结束进程 pid={pid}（{wait_result}）");

    if !listening.is_empty() {
        return Err(format!(
            "应用进程 pid={pid} 监听了 TCP 端口: {}",
            listening.join(", ")
        ));
    }
    println!("[smoke] 日志: {log_info}");
    match target {
        Target::Windows => println!(
            "[smoke] PASS: 解压后可直接启动，{wait_secs}s 内保持运行，未监听 TCP 端口（PATH 不含 Python/Node）"
        ),
        Target::Linux => println!(
            "[smoke] PASS: 解压后可直接启动，{wait_secs}s 内保持运行，/proc 检查未监听 TCP 端口（PATH=/usr/bin:/bin）"
        ),
    }
    Ok(())
}

fn cmd_smoke(root: &Path, args: &[String]) -> Result<i32, String> {
    let mut archive_arg: Option<String> = None;
    let mut target_arg: Option<String> = None;
    let mut keep = false;
    let mut wait_secs: u64 = 4;
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--keep" {
            keep = true;
        } else if a == "--wait" {
            let raw = args
                .get(i + 1)
                .ok_or_else(|| "--wait 需要秒数（1-120）".to_string())?;
            wait_secs = raw
                .parse::<u64>()
                .map_err(|_| format!("--wait 需要整数秒，收到: {raw}"))?;
            i += 1;
        } else if let Some(raw) = a.strip_prefix("--wait=") {
            wait_secs = raw
                .parse::<u64>()
                .map_err(|_| format!("--wait 需要整数秒，收到: {raw}"))?;
        } else if a == "--zip" || a == "--archive" {
            let raw = args.get(i + 1).ok_or_else(|| format!("{a} 需要归档路径"))?;
            archive_arg = Some(raw.clone());
            i += 1;
        } else if let Some(raw) = a
            .strip_prefix("--zip=")
            .or_else(|| a.strip_prefix("--archive="))
        {
            archive_arg = Some(raw.to_string());
        } else if a == "--target" {
            let raw = args
                .get(i + 1)
                .ok_or_else(|| "--target 需要 windows 或 linux".to_string())?;
            target_arg = Some(raw.clone());
            i += 1;
        } else if let Some(raw) = a.strip_prefix("--target=") {
            target_arg = Some(raw.to_string());
        } else {
            return Err(format!(
                "未知的 smoke 参数: {a}（用法: xtask smoke [--target windows|linux] [--archive <file>|--zip <zip>] [--wait <秒>] [--keep]）"
            ));
        }
        i += 1;
    }
    if wait_secs == 0 || wait_secs > 120 {
        return Err("--wait 必须在 1..=120 秒".to_string());
    }
    let target = match target_arg.as_deref() {
        Some(raw) => Target::parse(raw)?,
        None => Target::host_default()?,
    };
    let (value, _) = read_nsh_json(root)?;
    let meta = meta_from_value(&value)?;
    validate_version(&meta.version)?;
    let archive_path = match archive_arg {
        Some(p) => {
            let pb = PathBuf::from(&p);
            if pb.is_absolute() { pb } else { root.join(pb) }
        }
        None => target.archive_path(root, &meta.version, env::consts::ARCH),
    };
    if !archive_path.is_file() {
        return Err(format!(
            "找不到 {} 发行归档: {}（先运行 xtask package --target {}）",
            target.name(),
            archive_path.display(),
            target.name()
        ));
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let smoke_dir = env::temp_dir().join(format!("re4x-smoke-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&smoke_dir)
        .map_err(|e| format!("创建临时目录 {} 失败: {e}", smoke_dir.display()))?;
    let result = smoke_once(&archive_path, &smoke_dir, &meta, target, wait_secs);
    if keep {
        println!("[smoke] 保留解压目录: {}", smoke_dir.display());
    } else {
        let mut last_err: Option<io::Error> = None;
        for attempt in 0..12 {
            match fs::remove_dir_all(&smoke_dir) {
                Ok(()) => {
                    println!("[smoke] 已清理临时目录 {}", smoke_dir.display());
                    last_err = None;
                    break;
                }
                Err(e) => {
                    last_err = Some(e);
                    if attempt < 11 {
                        std::thread::sleep(Duration::from_millis(250));
                    }
                }
            }
        }
        if let Some(e) = last_err {
            eprintln!("[smoke] warning: 清理 {} 失败: {e}", smoke_dir.display());
        }
    }
    result?;
    Ok(0)
}

// ---------------------------------------------------------------------------
// Tests for the pure helpers live here; CLI-level tests are in tests/cli.rs.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "{\n  \"name\": \"RE4x SD Enhance\",\n  \"version\": \"3.0.0\",\n  \"build\": 1,\n  \"nested\": {\n    \"version\": \"9.9.9\",\n    \"build\": 99\n  },\n  \"appearance\": \"system\"\n}\n";

    #[test]
    fn replace_version_keeps_rest_and_ignores_nested_fields() {
        let out = replace_top_level_field(SAMPLE, "version", "\"3.1.0\"").unwrap();
        assert_eq!(
            out,
            SAMPLE.replace("\"version\": \"3.0.0\"", "\"version\": \"3.1.0\"")
        );
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["version"], "3.1.0");
        assert_eq!(v["nested"]["version"], "9.9.9");
    }

    #[test]
    fn replace_build_keeps_rest_and_ignores_nested_fields() {
        let out = replace_top_level_field(SAMPLE, "build", "2").unwrap();
        assert_eq!(out, SAMPLE.replace("\"build\": 1,", "\"build\": 2,"));
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["build"], 2);
        assert_eq!(v["nested"]["build"], 99);
    }

    #[test]
    fn missing_field_is_an_error() {
        assert!(replace_top_level_field(SAMPLE, "license", "\"MIT\"").is_err());
    }

    #[test]
    fn version_validation() {
        for ok in ["0.1.0", "3.0.0", "12.345.678"] {
            assert!(validate_version(ok).is_ok(), "{ok}");
        }
        for bad in [
            "3.0",
            "v3.0.0",
            "3.0.0.1",
            "3..0",
            "3.0.0-beta",
            "a.b.c",
            "3.0.0 ",
        ] {
            assert!(validate_version(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn baseline_parsing() {
        let h1 = "a".repeat(64);
        let h2 = "b".repeat(64);
        let text = format!("{h1}  tools\\ffmpeg.exe\n{h2}  tools/models/a.param\n");
        let entries = parse_baseline(&text).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].rel, "tools/ffmpeg.exe");
        assert_eq!(entries[0].hash, h1);
        assert_eq!(entries[1].rel, "tools/models/a.param");
        assert!(parse_baseline("xyz  tools/a.exe\n").is_err());
        assert!(parse_baseline("00ff  ../escape.exe\n").is_err());
    }

    #[test]
    fn embedded_baseline_is_valid() {
        let entries = parse_baseline(EMBEDDED_BASELINE).unwrap();
        assert!(entries.iter().any(|e| e.rel == "tools/ffmpeg.exe"));
        assert!(entries.iter().any(|e| e.rel.starts_with("tools/models/")));
        // Filter-only manifest selects ffmpeg + models even if the baseline still
        // carries retired engine/vcomp entries until the lead syncs it.
        let selected = select_target_baseline(Target::Windows, &entries).unwrap();
        assert!(selected.iter().any(|e| e.release_rel == "tools/ffmpeg.exe"));
        assert!(
            !selected
                .iter()
                .any(|e| !e.release_rel.starts_with(MODELS_PREFIX)
                    && (e.release_rel.contains("realesrgan")
                        || e.release_rel.ends_with("vcomp140.dll")))
        );
    }

    #[test]
    fn target_parsing_and_release_names() {
        assert_eq!(Target::parse("windows").unwrap(), Target::Windows);
        assert_eq!(Target::parse("linux").unwrap(), Target::Linux);
        for bad in ["web", "macos", "Windows", "linux ", ""] {
            assert!(Target::parse(bad).is_err(), "{bad}");
        }
        #[cfg(windows)]
        assert_eq!(Target::host_default().unwrap(), Target::Windows);
        #[cfg(target_os = "linux")]
        assert_eq!(Target::host_default().unwrap(), Target::Linux);
        assert!(Target::host_default().is_ok());

        let arch = "x86_64";
        assert_eq!(
            Target::Windows.release_top("3.1.0", arch),
            "RE4x-SD-Enhance-v3.1.0-windows-x86_64"
        );
        assert_eq!(
            Target::Windows.archive_name("3.1.0", arch),
            "RE4x-SD-Enhance-v3.1.0-windows-x86_64.zip"
        );
        assert_eq!(
            Target::Linux.release_top("3.1.0", arch),
            "RE4x-SD-Enhance-v3.1.0-linux-x86_64"
        );
        assert_eq!(
            Target::Linux.archive_name("3.1.0", arch),
            "RE4x-SD-Enhance-v3.1.0-linux-x86_64.tar.gz"
        );
        assert_ne!(
            Target::Windows.release_top("3.1.0", arch),
            Target::Linux.release_top("3.1.0", arch)
        );
        assert_eq!(
            Target::Windows.main_program_name("RE4x SD Enhance"),
            "RE4x SD Enhance.exe"
        );
        assert_eq!(
            Target::Linux.main_program_name("RE4x SD Enhance"),
            "RE4xSDEnhance"
        );
        assert_eq!(Target::Windows.nsh_out_rel(), "release/.nsh-out");
        assert_eq!(Target::Linux.nsh_out_rel(), "release/.nsh-out-linux");
    }

    #[test]
    fn linux_program_name_strips_whitespace_like_real_nsh_package() {
        // Measured on NSH 0.10.1: /tmp/re4x-nsh-package-probe/RE4x SD Enhance/ contains RE4xSDEnhance.
        assert_eq!(strip_whitespace_name("RE4x SD Enhance"), "RE4xSDEnhance");
        assert_eq!(strip_whitespace_name("  My\tApp \n Name "), "MyAppName");
        assert_eq!(strip_whitespace_name("NoSpace"), "NoSpace");
        assert_eq!(strip_whitespace_name("   "), "");
        assert_eq!(
            Target::Linux.main_program_name("RE4x SD Enhance"),
            "RE4xSDEnhance"
        );
        assert_eq!(
            Target::Windows.main_program_name("RE4x SD Enhance"),
            "RE4x SD Enhance.exe"
        );
    }

    #[test]
    fn linux_main_program_candidates_use_whitespace_strip_and_desktop_exec() {
        let desktop = "[Desktop Entry]\nType=Application\nName=RE4x SD Enhance\nExec=RE4xSDEnhance\nStartupWMClass=com.hu568.re4x\n";
        assert_eq!(
            linux_exec_names_from_desktop_text(desktop),
            vec!["RE4xSDEnhance".to_string()]
        );
        let quoted =
            "[Desktop Entry]\nExec=\"My App Bin\" %U\nExec='/opt/ignored' --x\nExec=second-tool\n";
        assert_eq!(
            linux_exec_names_from_desktop_text(quoted),
            vec!["My App Bin".to_string(), "second-tool".to_string()]
        );
        assert_eq!(
            linux_main_program_candidates("RE4x SD Enhance", &["OtherName".to_string()]),
            vec![
                "RE4xSDEnhance".to_string(),
                "OtherName".to_string(),
                "RE4x SD Enhance".to_string(),
            ]
        );
        // Display name with spaces is only a last-resort compatibility candidate.
        assert_eq!(
            linux_main_program_candidates("RE4x SD Enhance", &[]),
            vec!["RE4xSDEnhance".to_string(), "RE4x SD Enhance".to_string()]
        );
    }

    #[test]
    fn runtime_manifests_are_filter_only() {
        assert_eq!(Target::Windows.runtime_tools(), WINDOWS_TOOLS.as_slice());
        assert_eq!(Target::Linux.runtime_tools(), LINUX_TOOLS.as_slice());
        assert_eq!(WINDOWS_TOOLS, [("ffmpeg.exe", "ffmpeg.exe")]);
        assert_eq!(LINUX_TOOLS, [("linux/ffmpeg", "ffmpeg")]);
        for target in [Target::Windows, Target::Linux] {
            for (source, release) in target.runtime_tools() {
                let both = format!("{source} {release}");
                assert!(!both.contains("realesrgan"));
                assert!(!both.contains("vcomp140"));
            }
        }
        assert!(
            !Target::Linux
                .runtime_tools()
                .iter()
                .any(|(_, r)| r.ends_with(".exe") || r.ends_with(".dll"))
        );
    }

    #[test]
    fn baseline_selection_is_target_specific() {
        let hw = "1".repeat(64);
        let he = "2".repeat(64);
        let hd = "3".repeat(64);
        let hl = "4".repeat(64);
        let hm = "5".repeat(64);
        let hp = "6".repeat(64);
        let text = format!(
            "{hw}  tools\\ffmpeg.exe\n{he}  tools\\realesrgan-ncnn-vulkan.exe\n{hd}  tools\\vcomp140.dll\n{hl}  tools\\linux\\ffmpeg\n{hm}  tools\\models\\a.bin\n{hp}  tools\\models\\b.param\n"
        );
        let entries = parse_baseline(&text).unwrap();
        let win = select_target_baseline(Target::Windows, &entries).unwrap();
        let win_rows: Vec<(&str, &str, &str)> = win
            .iter()
            .map(|s| {
                (
                    s.source_rel.as_str(),
                    s.release_rel.as_str(),
                    s.hash.as_str(),
                )
            })
            .collect();
        assert_eq!(
            win_rows,
            vec![
                ("tools/ffmpeg.exe", "tools/ffmpeg.exe", hw.as_str()),
                ("tools/models/a.bin", "tools/models/a.bin", hm.as_str()),
                ("tools/models/b.param", "tools/models/b.param", hp.as_str()),
            ]
        );
        let lin = select_target_baseline(Target::Linux, &entries).unwrap();
        let lin_rows: Vec<(&str, &str, &str)> = lin
            .iter()
            .map(|s| {
                (
                    s.source_rel.as_str(),
                    s.release_rel.as_str(),
                    s.hash.as_str(),
                )
            })
            .collect();
        assert_eq!(
            lin_rows,
            vec![
                ("tools/linux/ffmpeg", "tools/ffmpeg", hl.as_str()),
                ("tools/models/a.bin", "tools/models/a.bin", hm.as_str()),
                ("tools/models/b.param", "tools/models/b.param", hp.as_str()),
            ]
        );

        let no_linux = text
            .lines()
            .filter(|l| !l.contains("linux"))
            .collect::<Vec<_>>()
            .join("\n");
        let err =
            select_target_baseline(Target::Linux, &parse_baseline(&no_linux).unwrap()).unwrap_err();
        assert!(err.contains("tools/linux/ffmpeg"), "{err}");
        assert!(
            select_target_baseline(Target::Windows, &parse_baseline(&no_linux).unwrap()).is_ok()
        );

        let no_models = format!("{hw}  tools\\ffmpeg.exe\n{hl}  tools\\linux\\ffmpeg\n");
        let entries = parse_baseline(&no_models).unwrap();
        assert!(
            select_target_baseline(Target::Windows, &entries)
                .unwrap_err()
                .contains("models")
        );
        assert!(
            select_target_baseline(Target::Linux, &entries)
                .unwrap_err()
                .contains("models")
        );
    }

    #[test]
    fn archive_entry_names_reject_traversal_and_windows_paths() {
        for good in [
            "top/a.txt",
            "RE4x SD Enhance/tools/ffmpeg",
            "top/nsh/assets/a-b_c.txt",
        ] {
            assert!(validate_archive_entry_name(good).is_ok(), "{good}");
        }
        for bad in [
            "", "/abs", "top\\a", "C:/a", "top/a:b", "../a", "top/../a", "top//a", "./a", "top/.",
        ] {
            assert!(validate_archive_entry_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn proc_net_tcp_parser_finds_only_app_listening_inodes() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000 1000 0 12345 1 0 0 10 0\n   1: 00000000:0050 00000000:0000 0A 00000000:00000000 00:00000000 00000000 1000 0 77777\n   2: 0100007F:1F91 0100007F:9999 01 00000000:00000000 00:00000000 00000000 1000 0 12345\n";
        let inodes: BTreeSet<u32> = [12345u32].into_iter().collect();
        assert_eq!(
            listening_ports_from_proc_tcp(table, &inodes),
            vec!["127.0.0.1:8080".to_string()]
        );
        assert!(listening_ports_from_proc_tcp(table, &BTreeSet::new()).is_empty());
    }

    #[test]
    fn runner_profile_env_is_panic_abort_and_size_optimized() {
        assert_eq!(
            RUNNER_PROFILE_ENV,
            [
                ("CARGO_PROFILE_RUNNER_PANIC", "abort"),
                ("CARGO_PROFILE_RUNNER_OPT_LEVEL", "z"),
            ]
        );
    }

    #[test]
    fn upx_keeps_the_first_icon_group_for_explorer() {
        assert_eq!(UPX_ARGS[2], "--compress-icons=2");
    }

    #[test]
    fn archive_mode_is_a_fixed_policy_not_the_staged_mode() {
        // Even with a 0777 staged file (what WSL DrvFS reports for everything),
        // the tar header must be exactly the normalized policy: 0755 only for the
        // release-root main program and tools/ffmpeg, 0644 for every other file.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("re4x-archive-mode-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        let file = dir.join("staged");
        fs::write(&file, b"x").expect("write temp file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o777)).expect("chmod 0777");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = fs::metadata(&file).expect("metadata");
            assert_eq!(
                meta.permissions().mode() & 0o777,
                0o777,
                "fixture must be staged 0777 to prove it is not inherited"
            );
        }
        let main = "RE4xSDEnhance";
        assert_eq!(archive_mode("RE4xSDEnhance", main), 0o755);
        assert_eq!(archive_mode("tools/ffmpeg", main), 0o755);
        for rel in [
            "README.md",
            "docs/usage.md",
            "LICENSE",
            "RELEASE_INFO.txt",
            "com.hu568.re4x.desktop",
            "nsh/app.json",
            "nsh/assets/note.txt",
            "tools/models/a.param",
            "tools/models/a.bin",
        ] {
            assert_eq!(archive_mode(rel, main), 0o644, "{rel} must be 0644");
        }
        // A spaced display-name main program is still the only 0755 at the root.
        assert_eq!(archive_mode("RE4x SD Enhance", "RE4x SD Enhance"), 0o755);
        assert_eq!(archive_mode("LICENSE", "RE4x SD Enhance"), 0o644);
        let _ = fs::remove_dir_all(&dir);
    }
}
