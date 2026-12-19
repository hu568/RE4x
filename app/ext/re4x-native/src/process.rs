//! Subprocess execution for the media adapters.
//!
//! Every child (realesrgan engine, ffmpeg, ffprobe) goes through this module:
//!
//! - argument vectors only, never a shell;
//! - `CREATE_NO_WINDOW` on Windows (the GUI itself is a windowless process);
//! - stdout and stderr are drained concurrently by reader threads, so a
//!   verbose child (the engine and ffmpeg are both chatty) cannot fill a pipe
//!   buffer and deadlock;
//! - every child is assigned to a Windows Job Object with
//!   `KILL_ON_JOB_CLOSE`; timeouts and `shutdown_all()` terminate the whole
//!   process tree, and closing the job handle kills any surviving helper;
//! - a global registry of live jobs lets the API layer stop everything when
//!   the window closes;
//! - stdout can be consumed line by line while the process runs
//!   (`run_streaming`, used for `ffmpeg -progress pipe:1`), or the caller can
//!   be polled on an interval (`run_polling`, used to count output files while
//!   the engine walks a directory).

use std::fmt;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
};

/// 0x08000000: start the child without allocating a console window.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// `CreateJobObjectW` is gated behind the `Win32_Security` feature in
// windows-sys (because of SECURITY_ATTRIBUTES in its signature); we pass NULL
// for both arguments, so declare the single entry point we need directly.
#[allow(non_snake_case)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(lpJobAttributes: *const core::ffi::c_void, lpName: *const u16) -> HANDLE;
}

/// Captured result of one finished (or timed-out / terminated) child process.
#[derive(Debug, Clone, Default)]
pub struct ProcessOutput {
    /// Exit code, when the process terminated normally.
    pub code: Option<i32>,
    /// Everything the process wrote to stdout (lossily decoded as UTF-8).
    pub stdout: String,
    /// Everything the process wrote to stderr (lossily decoded as UTF-8).
    pub stderr: String,
    /// True when the timeout elapsed and the whole job was terminated.
    pub timed_out: bool,
}

impl ProcessOutput {
    /// True only for a clean exit with code 0.
    pub fn success(&self) -> bool {
        !self.timed_out && self.code == Some(0)
    }

    /// The last `max_chars` characters of the stripped stderr (ffmpeg prints
    /// its banner first and the real error last, so head truncation would
    /// lose the useful message).
    pub fn stderr_tail(&self, max_chars: usize) -> String {
        tail_chars(&self.stderr, max_chars)
    }

    /// The last `max_chars` characters of the stripped stdout.
    pub fn stdout_tail(&self, max_chars: usize) -> String {
        tail_chars(&self.stdout, max_chars)
    }
}

/// Return the trimmed tail of `text` holding at most `max_chars` characters.
pub fn tail_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    let count = trimmed.chars().count();
    if count <= max_chars {
        return trimmed.to_owned();
    }
    trimmed.chars().skip(count - max_chars).collect()
}

/// A failure to launch or supervise a process (not a non-zero exit code).
#[derive(Debug, Clone)]
pub struct ProcessError {
    pub message: String,
}

impl ProcessError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ProcessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProcessError {}

// ---------------------------------------------------------------------------
// Windows Job Objects + global registry
// ---------------------------------------------------------------------------

struct JobHandle {
    handle: HANDLE,
}

// The raw kernel handle is thread-safe: the Win32 job API is documented as
// usable concurrently and the handle stays valid while the Arc lives.
unsafe impl Send for JobHandle {}
unsafe impl Sync for JobHandle {}

impl JobHandle {
    fn create() -> std::io::Result<Arc<Self>> {
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            unsafe { CloseHandle(handle) };
            return Err(err);
        }
        Ok(Arc::new(Self { handle }))
    }

    fn assign(&self, child: &Child) -> std::io::Result<()> {
        let ok = unsafe { AssignProcessToJobObject(self.handle, child.as_raw_handle() as HANDLE) };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    /// Kill every process still attached to the job (the direct child and all
    /// descendants, even ones that outlived their parent).
    fn terminate(&self, exit_code: u32) {
        unsafe {
            TerminateJobObject(self.handle, exit_code);
        }
    }
}

impl Drop for JobHandle {
    fn drop(&mut self) {
        // KILL_ON_JOB_CLOSE: closing the last handle terminates any process
        // still in the job.
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

fn registry() -> &'static Mutex<Vec<Arc<JobHandle>>> {
    static REGISTRY: OnceLock<Mutex<Vec<Arc<JobHandle>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Vec::new()))
}

fn lock_registry() -> std::sync::MutexGuard<'static, Vec<Arc<JobHandle>>> {
    registry().lock().unwrap_or_else(|e| e.into_inner())
}

/// Removes the job from the registry when the run finishes (including on panic).
struct Registration {
    job: Arc<JobHandle>,
}

impl Registration {
    fn new(job: &Arc<JobHandle>) -> Self {
        lock_registry().push(job.clone());
        Self { job: job.clone() }
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        lock_registry().retain(|j| !Arc::ptr_eq(j, &self.job));
    }
}

/// Terminate every child process tree currently running under this crate.
///
/// Called by `api::shutdown` when the window closes. Safe to call at any time
/// and in any state; a later child simply registers as usual. Blocking calls
/// waiting on those children observe a non-zero exit code and return an error.
pub fn shutdown_all() {
    let jobs: Vec<Arc<JobHandle>> = { lock_registry().clone() };
    for job in jobs {
        job.terminate(1);
    }
}

/// Number of live registered process trees (mostly useful for tests/diagnostics).
pub fn active_count() -> usize {
    lock_registry().len()
}

// ---------------------------------------------------------------------------
// Spawning + waiting
// ---------------------------------------------------------------------------

struct Started {
    child: Child,
    job: Arc<JobHandle>,
    _registration: Registration,
    pid: u32,
}

fn start(program: &Path, args: &[String], cwd: Option<&Path>) -> Result<Child, ProcessError> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    cmd.spawn()
        .map_err(|e| ProcessError::new(format!("无法启动 {}：{e}", program.display())))
}

fn start_registered(program: &Path, args: &[String], cwd: Option<&Path>) -> Result<Started, ProcessError> {
    let mut child = start(program, args, cwd)?;
    let job = match JobHandle::create().and_then(|j| {
        j.assign(&child)?;
        Ok(j)
    }) {
        Ok(job) => job,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ProcessError::new(format!(
                "无法为子进程创建 Job Object：{e}"
            )));
        }
    };
    let registration = Registration::new(&job);
    let pid = child.id();
    Ok(Started {
        child,
        job,
        _registration: registration,
        pid,
    })
}

/// Wait for the child with an optional timeout. On timeout or error the whole
/// job is terminated so no grandchild process can keep running (or keep the
/// stdout/stderr pipes open). Returns `(exit_code, timed_out)`.
fn wait_child(
    started: &mut Started,
    timeout: Option<Duration>,
    mut tick: Option<&mut dyn FnMut()>,
    interval: Duration,
) -> Result<(Option<i32>, bool), ProcessError> {
    let begin = Instant::now();
    let deadline = timeout.map(|t| begin + t);
    let mut next_tick = begin + interval;
    loop {
        match started.child.try_wait() {
            Ok(Some(status)) => {
                // The direct child is done; make sure no helper that inherited
                // the pipes stays alive (which would block the reader join).
                started.job.terminate(0);
                return Ok((status.code(), false));
            }
            Ok(None) => {}
            Err(e) => {
                started.job.terminate(1);
                let _ = started.child.wait();
                return Err(ProcessError::new(format!(
                    "等待进程（pid {}）失败：{e}",
                    started.pid
                )));
            }
        }

        let now = Instant::now();
        if let Some(dl) = deadline {
            if now >= dl {
                started.job.terminate(1);
                let status = started.child.wait().ok();
                return Ok((status.and_then(|s| s.code()), true));
            }
        }
        if let Some(t) = tick.as_deref_mut() {
            if now >= next_tick {
                t();
                next_tick = Instant::now() + interval;
            }
        }

        // Short naps keep the timeout responsive; never sleep past the
        // deadline or the next poll tick.
        let mut nap = Duration::from_millis(15);
        if let Some(dl) = deadline {
            let remaining = dl.saturating_duration_since(Instant::now());
            if remaining < nap {
                nap = remaining;
            }
        }
        if tick.is_some() {
            let until_tick = next_tick.saturating_duration_since(Instant::now());
            if until_tick < nap {
                nap = until_tick;
            }
        }
        if !nap.is_zero() {
            std::thread::sleep(nap);
        }
    }
}

fn read_all<R: Read>(pipe: Option<R>) -> String {
    let Some(mut pipe) = pipe else {
        return String::new();
    };
    let mut buf = Vec::new();
    let _ = pipe.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Run `program` with an explicit argument vector, capture stdout/stderr, and
/// wait for exit. No shell is involved. On timeout the whole job tree is
/// killed and `ProcessOutput::timed_out` is set.
pub fn run(
    program: &Path,
    args: &[String],
    cwd: Option<&Path>,
    timeout: Option<Duration>,
) -> Result<ProcessOutput, ProcessError> {
    let mut started = start_registered(program, args, cwd)?;
    let stdout_pipe: Option<ChildStdout> = started.child.stdout.take();
    let stderr_pipe: Option<ChildStderr> = started.child.stderr.take();

    std::thread::scope(|scope| {
        let out_thread = scope.spawn(move || read_all(stdout_pipe));
        let err_thread = scope.spawn(move || read_all(stderr_pipe));
        let waited = wait_child(&mut started, timeout, None, Duration::from_millis(500));
        let stdout = out_thread.join().unwrap_or_default();
        let stderr = err_thread.join().unwrap_or_default();
        match waited {
            Ok((code, timed_out)) => Ok(ProcessOutput {
                code,
                stdout,
                stderr,
                timed_out,
            }),
            Err(e) => Err(e),
        }
    })
}

/// Like `run`, but each stdout line is handed to `on_line` (without the line
/// terminator) while the process is still running. Used for
/// `ffmpeg -progress pipe:1`: progress is reported as ffmpeg emits it. The
/// returned `ProcessOutput::stdout` still contains the collected stdout.
pub fn run_streaming<F>(
    program: &Path,
    args: &[String],
    cwd: Option<&Path>,
    timeout: Option<Duration>,
    mut on_line: F,
) -> Result<ProcessOutput, ProcessError>
where
    F: FnMut(&str) + Send,
{
    let mut started = start_registered(program, args, cwd)?;
    let stdout_pipe: Option<ChildStdout> = started.child.stdout.take();
    let stderr_pipe: Option<ChildStderr> = started.child.stderr.take();

    std::thread::scope(|scope| {
        let out_thread = scope.spawn(move || -> String {
            let mut collected = String::new();
            let Some(pipe) = stdout_pipe else {
                return collected;
            };
            let mut reader = BufReader::new(pipe);
            let mut buf: Vec<u8> = Vec::new();
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf) {
                    Ok(0) => break,
                    Ok(_) => {
                        let text = String::from_utf8_lossy(&buf).into_owned();
                        let line = text.trim_end_matches(['\r', '\n']);
                        collected.push_str(&text);
                        on_line(line);
                    }
                    Err(_) => break,
                }
            }
            collected
        });
        let err_thread = scope.spawn(move || read_all(stderr_pipe));
        let waited = wait_child(&mut started, timeout, None, Duration::from_millis(500));
        let stdout = out_thread.join().unwrap_or_default();
        let stderr = err_thread.join().unwrap_or_default();
        match waited {
            Ok((code, timed_out)) => Ok(ProcessOutput {
                code,
                stdout,
                stderr,
                timed_out,
            }),
            Err(e) => Err(e),
        }
    })
}

/// Like `run`, but the calling thread calls `on_tick` every `interval` while
/// the child is still running, plus once more after it finishes. Used by the
/// engine directory batch to count finished output files. `on_tick` runs on
/// the calling thread (it is not required to be `Send`).
pub fn run_polling<F>(
    program: &Path,
    args: &[String],
    cwd: Option<&Path>,
    timeout: Option<Duration>,
    interval: Duration,
    mut on_tick: F,
) -> Result<ProcessOutput, ProcessError>
where
    F: FnMut(),
{
    let mut started = start_registered(program, args, cwd)?;
    let stdout_pipe: Option<ChildStdout> = started.child.stdout.take();
    let stderr_pipe: Option<ChildStderr> = started.child.stderr.take();

    std::thread::scope(|scope| {
        let out_thread = scope.spawn(move || read_all(stdout_pipe));
        let err_thread = scope.spawn(move || read_all(stderr_pipe));
        let waited = wait_child(&mut started, timeout, Some(&mut on_tick), interval);
        // Final tick once the process is gone (old Python behaviour), so the
        // caller sees the completed count even for a very short run.
        if waited.is_ok() {
            on_tick();
        }
        let stdout = out_thread.join().unwrap_or_default();
        let stderr = err_thread.join().unwrap_or_default();
        match waited {
            Ok((code, timed_out)) => Ok(ProcessOutput {
                code,
                stdout,
                stderr,
                timed_out,
            }),
            Err(e) => Err(e),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(value: &str) -> String {
        value.to_owned()
    }

    #[test]
    fn captures_stdout_and_stderr() {
        let out = run(
            Path::new("cmd.exe"),
            &[s("/C"), s("echo hello-out & echo hello-err 1>&2")],
            None,
            Some(Duration::from_secs(20)),
        )
        .expect("spawn cmd");
        assert!(out.success(), "code={:?} stderr={}", out.code, out.stderr);
        assert!(out.stdout.contains("hello-out"), "stdout={}", out.stdout);
        assert!(out.stderr.contains("hello-err"), "stderr={}", out.stderr);
        assert!(!out.timed_out);
    }

    #[test]
    fn timeout_kills_the_child() {
        let began = Instant::now();
        let out = run(
            Path::new("cmd.exe"),
            &[s("/C"), s("ping -n 30 127.0.0.1 > nul")],
            None,
            Some(Duration::from_millis(400)),
        )
        .expect("spawn cmd");
        assert!(out.timed_out, "expected a timeout, got code={:?}", out.code);
        assert_eq!(out.code, Some(1));
        assert!(!out.success());
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "timeout took too long: {:?}",
            began.elapsed()
        );
    }

    #[test]
    fn streams_stdout_lines_while_running() {
        let mut lines: Vec<String> = Vec::new();
        let out = run_streaming(
            Path::new("cmd.exe"),
            &[s("/C"), s("echo line-a& echo line-b& echo line-c")],
            None,
            Some(Duration::from_secs(20)),
            |line| lines.push(line.to_owned()),
        )
        .expect("spawn cmd");
        assert!(out.success(), "stderr={}", out.stderr);
        assert_eq!(lines, vec!["line-a", "line-b", "line-c"]);
        assert!(out.stdout.contains("line-a"));
    }

    #[test]
    fn polling_ticks_while_running_and_once_after() {
        let ticks = std::sync::atomic::AtomicU32::new(0);
        let out = run_polling(
            Path::new("cmd.exe"),
            &[s("/C"), s("ping -n 2 127.0.0.1 > nul")],
            None,
            Some(Duration::from_secs(30)),
            Duration::from_millis(100),
            || {
                ticks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            },
        )
        .expect("spawn cmd");
        assert!(out.success(), "code={:?} stderr={}", out.code, out.stderr);
        assert!(
            ticks.load(std::sync::atomic::Ordering::SeqCst) >= 2,
            "expected ticks while running + final tick"
        );
    }

    #[test]
    fn missing_program_is_a_process_error_not_a_panic() {
        let err = run(
            Path::new(r"Z:\definitely\missing\program.exe"),
            &[],
            None,
            Some(Duration::from_secs(5)),
        )
        .unwrap_err();
        assert!(err.message.contains("无法启动"), "message={}", err.message);
    }

    #[test]
    fn tail_chars_keeps_the_end() {
        assert_eq!(tail_chars("  abcdef  ", 3), "def");
        assert_eq!(tail_chars("abc", 10), "abc");
    }
}
