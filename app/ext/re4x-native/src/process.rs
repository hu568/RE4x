//! Subprocess execution for the media adapters.
//!
//! Every child (ffmpeg, ffprobe, and any helper tool) goes through this module:
//!
//! - argument vectors only, never a shell;
//! - on Windows: CREATE_NO_WINDOW (the GUI itself is a windowless process) and
//!   one Job Object per child with KILL_ON_JOB_CLOSE;
//! - on Unix: every child leads its own process group (pgid == child pid), so
//!   timeouts and shutdown_all() can signal the whole tree, the direct child
//!   and every descendant that stayed in the group;
//! - stdout and stderr are drained concurrently by reader threads, so a
//!   verbose child (ffmpeg is chatty) cannot fill a pipe buffer and deadlock;
//! - timeouts and shutdown_all() terminate the whole process tree, and after a
//!   normal exit any helper still attached to the tree is terminated too so
//!   inherited pipes are released and reader threads finish;
//! - a global registry of live jobs / process groups lets the API layer stop
//!   everything when the window closes;
//! - stdout can be consumed line by line while the process runs
//!   (run_streaming, used for ffmpeg -progress pipe:1), or the caller can be
//!   polled on an interval (run_polling).

use std::fmt;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::io::AsRawHandle;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
#[cfg(windows)]
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};

#[cfg(unix)]
use std::os::unix::process::CommandExt;

/// 0x08000000: start the child without allocating a console window.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// POSIX SIGKILL (9 on Linux, macOS, the BSDs and other Unix systems).
#[cfg(unix)]
const SIGKILL: i32 = 9;

// The platform C library's kill(2). A negative pid addresses the process group
// with that id; no extra crate dependency is needed for this single call.
#[cfg(unix)]
unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

// CreateJobObjectW is gated behind the Win32_Security feature in
// windows-sys (because of SECURITY_ATTRIBUTES in its signature); we pass NULL
// for both arguments, so declare the single entry point we need directly.
#[cfg(windows)]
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
// Process-tree handles (Windows Job Object / Unix process group) + registry
// ---------------------------------------------------------------------------
//
// Windows: one Job Object per child with KILL_ON_JOB_CLOSE.
// Unix: the child is spawned as its own process group leader (pgid == pid),
// and the handle is that group id; a signal to -pgid reaches the whole tree.

#[cfg(windows)]
struct JobHandle {
    handle: HANDLE,
}

// The raw kernel handle is thread-safe: the Win32 job API is documented as
// usable concurrently and the handle stays valid while the Arc lives.
#[cfg(windows)]
unsafe impl Send for JobHandle {}
#[cfg(windows)]
unsafe impl Sync for JobHandle {}

#[cfg(windows)]
impl JobHandle {
    fn create() -> std::io::Result<Self> {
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
        Ok(Self { handle })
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

#[cfg(windows)]
impl Drop for JobHandle {
    fn drop(&mut self) {
        // KILL_ON_JOB_CLOSE: closing the last handle terminates any process
        // still in the job.
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

/// The per-child tree handle: a Job Object on Windows, a process group on Unix.
#[cfg(windows)]
type TreeHandle = JobHandle;

/// Unix process group led by the child (created at spawn with process_group(0)).
#[cfg(unix)]
struct ProcessGroup {
    /// Process group id (== the direct child's pid). Descendants stay in the
    /// group unless they explicitly create their own session/group.
    pgid: i32,
}

#[cfg(unix)]
impl ProcessGroup {
    /// Kill every process in the group: the direct child if still alive, plus
    /// all descendants and helpers. Best effort; ESRCH simply means gone.
    fn terminate(&self, _exit_code: u32) {
        // SAFETY: kill(2) is always available on Unix; a negative pid targets
        // the process group whose id is the absolute value.
        unsafe {
            kill(-self.pgid, SIGKILL);
        }
    }
}

#[cfg(unix)]
type TreeHandle = ProcessGroup;

/// Attach a freshly spawned child to a fresh tree handle.
///
/// On Unix the process group was already created at spawn time (the handle
/// only records its id), so this cannot fail. On Windows a Job Object is
/// created with KILL_ON_JOB_CLOSE and the child is assigned to it.
fn attach_tree(child: &Child) -> std::io::Result<Arc<TreeHandle>> {
    #[cfg(windows)]
    {
        let job = Arc::new(JobHandle::create()?);
        job.assign(child)?;
        Ok(job)
    }
    #[cfg(unix)]
    {
        Ok(Arc::new(ProcessGroup {
            pgid: child.id() as i32,
        }))
    }
}

fn registry() -> &'static Mutex<Vec<Arc<TreeHandle>>> {
    static REGISTRY: OnceLock<Mutex<Vec<Arc<TreeHandle>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Vec::new()))
}

fn lock_registry() -> MutexGuard<'static, Vec<Arc<TreeHandle>>> {
    registry().lock().unwrap_or_else(|e| e.into_inner())
}

/// Removes the tree handle from the registry when the run finishes (including on panic).
struct Registration {
    tree: Arc<TreeHandle>,
}

impl Registration {
    fn new(tree: &Arc<TreeHandle>) -> Self {
        lock_registry().push(tree.clone());
        Self { tree: tree.clone() }
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        lock_registry().retain(|t| !Arc::ptr_eq(t, &self.tree));
    }
}

/// Terminate every child process tree currently running under this crate.
///
/// Called by api::shutdown when the window closes. Safe to call at any time
/// and in any state; a later child simply registers as usual. Blocking calls
/// waiting on those children observe a non-zero exit code (or, on Unix, a
/// signal death with no exit code) and return an error.
pub fn shutdown_all() {
    let trees: Vec<Arc<TreeHandle>> = { lock_registry().clone() };
    for tree in trees {
        tree.terminate(1);
    }
}

/// Number of live registered process trees (mostly useful for tests/diagnostics).
pub fn active_count() -> usize {
    lock_registry().len()
}

/// Serialises lib tests that spawn real children against the shutdown_all
/// test, which terminates every registered process tree in this process.
#[cfg(test)]
pub(crate) fn test_spawn_lock() -> MutexGuard<'static, ()> {
    static TEST_SPAWN_LOCK: Mutex<()> = Mutex::new(());
    TEST_SPAWN_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------
// Spawning + waiting
// ---------------------------------------------------------------------------

struct Started {
    child: Child,
    tree: Arc<TreeHandle>,
    _registration: Registration,
    pid: u32,
}

fn start(program: &Path, args: &[String], cwd: Option<&Path>) -> Result<Child, ProcessError> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    #[cfg(unix)]
    {
        // Put the child in a new process group led by itself (pgid == pid).
        // Everything it spawns inherits that group, so one signal to -pgid
        // terminates the whole tree on timeout or shutdown.
        cmd.process_group(0);
    }
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    cmd.spawn()
        .map_err(|e| ProcessError::new(format!("无法启动 {}：{e}", program.display())))
}

fn start_registered(
    program: &Path,
    args: &[String],
    cwd: Option<&Path>,
) -> Result<Started, ProcessError> {
    let mut child = start(program, args, cwd)?;
    let tree = match attach_tree(&child) {
        Ok(tree) => tree,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            #[cfg(windows)]
            let message = format!("无法为子进程创建 Job Object：{e}");
            #[cfg(unix)]
            let message = format!("无法登记子进程组：{e}");
            return Err(ProcessError::new(message));
        }
    };
    let registration = Registration::new(&tree);
    let pid = child.id();
    Ok(Started {
        child,
        tree,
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
                started.tree.terminate(0);
                return Ok((status.code(), false));
            }
            Ok(None) => {}
            Err(e) => {
                started.tree.terminate(1);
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
                started.tree.terminate(1);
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

    /// Spawn tests share the crate-wide registry, and shutdown_all() kills
    /// every registered tree, so serialize them (including system.rs's real
    /// ffmpeg probe test) behind process::test_spawn_lock().
    #[cfg(unix)]
    fn serial() -> MutexGuard<'static, ()> {
        super::test_spawn_lock()
    }

    /// Program + args that run one shell command line (cmd on Windows, sh on Unix).
    fn shell(command: &str) -> (std::path::PathBuf, Vec<String>) {
        #[cfg(windows)]
        {
            (
                Path::new("cmd.exe").to_path_buf(),
                vec![s("/C"), s(command)],
            )
        }
        #[cfg(unix)]
        {
            (
                Path::new("/bin/sh").to_path_buf(),
                vec![s("-c"), s(command)],
            )
        }
    }

    #[test]
    fn captures_stdout_and_stderr() {
        #[cfg(unix)]
        let _guard = serial();
        #[cfg(windows)]
        let command = "echo hello-out & echo hello-err 1>&2";
        #[cfg(unix)]
        let command = "echo hello-out; echo hello-err 1>&2";
        let (program, args) = shell(command);
        let out = run(&program, &args, None, Some(Duration::from_secs(20))).expect("spawn shell");
        assert!(out.success(), "code={:?} stderr={}", out.code, out.stderr);
        assert!(out.stdout.contains("hello-out"), "stdout={}", out.stdout);
        assert!(out.stderr.contains("hello-err"), "stderr={}", out.stderr);
        assert!(!out.timed_out);
    }

    #[test]
    fn timeout_kills_the_child() {
        #[cfg(unix)]
        let _guard = serial();
        #[cfg(windows)]
        let command = "ping -n 30 127.0.0.1 > nul";
        #[cfg(unix)]
        let command = "sleep 30";
        let (program, args) = shell(command);
        let began = Instant::now();
        let out =
            run(&program, &args, None, Some(Duration::from_millis(400))).expect("spawn shell");
        assert!(out.timed_out, "expected a timeout, got code={:?}", out.code);
        #[cfg(windows)]
        assert_eq!(out.code, Some(1));
        // On Unix the group is killed with SIGKILL, so there is no exit code.
        #[cfg(unix)]
        assert_eq!(out.code, None, "killed by SIGKILL: no exit code");
        assert!(!out.success());
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "timeout took too long: {:?}",
            began.elapsed()
        );
    }

    #[test]
    fn streams_stdout_lines_while_running() {
        #[cfg(unix)]
        let _guard = serial();
        let mut lines: Vec<String> = Vec::new();
        #[cfg(windows)]
        let command = "echo line-a& echo line-b& echo line-c";
        #[cfg(unix)]
        let command = "printf 'line-a\\nline-b\\nline-c\\n'";
        let (program, args) = shell(command);
        let out = run_streaming(
            &program,
            &args,
            None,
            Some(Duration::from_secs(20)),
            |line| lines.push(line.to_owned()),
        )
        .expect("spawn shell");
        assert!(out.success(), "stderr={}", out.stderr);
        assert_eq!(lines, vec!["line-a", "line-b", "line-c"]);
        assert!(out.stdout.contains("line-a"));
    }

    #[test]
    fn polling_ticks_while_running_and_once_after() {
        #[cfg(unix)]
        let _guard = serial();
        let ticks = std::sync::atomic::AtomicU32::new(0);
        #[cfg(windows)]
        let command = "ping -n 2 127.0.0.1 > nul";
        #[cfg(unix)]
        let command = "sleep 0.4";
        let (program, args) = shell(command);
        let out = run_polling(
            &program,
            &args,
            None,
            Some(Duration::from_secs(30)),
            Duration::from_millis(100),
            || {
                ticks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            },
        )
        .expect("spawn shell");
        assert!(out.success(), "code={:?} stderr={}", out.code, out.stderr);
        assert!(
            ticks.load(std::sync::atomic::Ordering::SeqCst) >= 2,
            "expected ticks while running + final tick"
        );
    }

    #[test]
    fn missing_program_is_a_process_error_not_a_panic() {
        #[cfg(windows)]
        let missing = Path::new(r"Z:\definitely\missing\program.exe");
        #[cfg(unix)]
        let missing = Path::new("/definitely/missing/program");
        let err = run(missing, &[], None, Some(Duration::from_secs(5))).unwrap_err();
        assert!(err.message.contains("无法启动"), "message={}", err.message);
    }

    #[test]
    fn tail_chars_keeps_the_end() {
        assert_eq!(tail_chars("  abcdef  ", 3), "def");
        assert_eq!(tail_chars("abc", 10), "abc");
    }

    // ── Unix process-group tests ───────────────────────────────────────────

    #[cfg(unix)]
    #[test]
    fn timeout_kills_the_whole_process_group_including_grandchildren() {
        let _guard = serial();
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("survived.txt");
        // The background subshell is a grandchild in the same process group:
        // it would create the marker after one second. sleep 30 keeps the
        // group alive until the timeout fires.
        let script = format!(
            "(sleep 1; echo survived > '{}') & sleep 30",
            marker.display()
        );
        let began = Instant::now();
        let out = run(
            Path::new("/bin/sh"),
            &[s("-c"), script],
            None,
            Some(Duration::from_millis(300)),
        )
        .expect("spawn shell");
        assert!(out.timed_out, "code={:?}", out.code);
        assert!(!out.success());
        assert!(
            began.elapsed() < Duration::from_secs(5),
            "timeout took too long: {:?}",
            began.elapsed()
        );
        // Give an escaped grandchild time to do its work if it had survived.
        std::thread::sleep(Duration::from_millis(1200));
        assert!(
            !marker.exists(),
            "grandchild must be killed with its process group"
        );
    }

    #[cfg(unix)]
    #[test]
    fn helpers_left_behind_are_killed_after_the_direct_child_exits() {
        let _guard = serial();
        // The background subshell inherits stdout and would keep the pipe open
        // for five seconds; the group teardown after the direct child exits
        // must kill it so the reader thread finishes promptly.
        let began = Instant::now();
        let out = run(
            Path::new("/bin/sh"),
            &[s("-c"), s("(sleep 5) & echo parent-done")],
            None,
            Some(Duration::from_secs(20)),
        )
        .expect("spawn shell");
        assert!(out.success(), "code={:?} stderr={}", out.code, out.stderr);
        assert!(out.stdout.contains("parent-done"), "stdout={}", out.stdout);
        assert!(
            began.elapsed() < Duration::from_secs(3),
            "helper kept the pipes open: {:?}",
            began.elapsed()
        );
    }

    #[cfg(unix)]
    #[test]
    fn terminating_a_registered_group_kills_descendants_and_drops_the_registration() {
        let _guard = serial();
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pgid.txt");
        // The shell prints its own pid, which is also the process group id
        // because run() spawned it with process_group(0).
        let script = format!("echo $$ > '{}'; sleep 30 & wait", pid_file.display());
        let worker = std::thread::spawn(move || {
            run(
                Path::new("/bin/sh"),
                &[s("-c"), script],
                None,
                Some(Duration::from_secs(30)),
            )
        });
        let mut pgid: Option<i32> = None;
        for _ in 0..500 {
            if let Ok(text) = std::fs::read_to_string(&pid_file) {
                if let Ok(value) = text.trim().parse::<i32>() {
                    pgid = Some(value);
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let pgid = pgid.expect("child wrote its pgid");
        let mut tree: Option<Arc<TreeHandle>> = None;
        for _ in 0..200 {
            if let Some(found) = lock_registry().iter().find(|t| t.pgid == pgid).cloned() {
                tree = Some(found);
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let tree = tree.expect("process group registered under its pgid");
        let began = Instant::now();
        tree.terminate(1);
        let out = worker.join().expect("runner thread").expect("spawn shell");
        assert!(!out.success(), "a terminated tree must not look successful");
        assert!(
            began.elapsed() < Duration::from_secs(5),
            "termination took too long: {:?}",
            began.elapsed()
        );
        // The registration is dropped when run() returns.
        let mut still_registered = true;
        for _ in 0..100 {
            still_registered = lock_registry().iter().any(|t| t.pgid == pgid);
            if !still_registered {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !still_registered,
            "registration must be removed after the run"
        );
    }

    #[cfg(unix)]
    #[test]
    fn shutdown_all_kills_every_registered_process_tree() {
        let _guard = serial();
        let dir = tempfile::tempdir().unwrap();
        let marker_a = dir.path().join("a.txt");
        let marker_b = dir.path().join("b.txt");
        // Each background subshell would create its marker after one second
        // if it survived the shutdown.
        let script_a = format!(
            "(sleep 1; echo survived > '{}') & sleep 30",
            marker_a.display()
        );
        let script_b = format!(
            "(sleep 1; echo survived > '{}') & sleep 30",
            marker_b.display()
        );
        let worker_a = std::thread::spawn(move || {
            run(
                Path::new("/bin/sh"),
                &[s("-c"), script_a],
                None,
                Some(Duration::from_secs(30)),
            )
        });
        let worker_b = std::thread::spawn(move || {
            run(
                Path::new("/bin/sh"),
                &[s("-c"), script_b],
                None,
                Some(Duration::from_secs(30)),
            )
        });
        let mut count = 0;
        for _ in 0..500 {
            count = active_count();
            if count >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(count >= 2, "expected two registered trees, got {count}");
        let began = Instant::now();
        shutdown_all();
        let out_a = worker_a.join().expect("worker a").expect("spawn a");
        let out_b = worker_b.join().expect("worker b").expect("spawn b");
        assert!(!out_a.success(), "tree a must be terminated");
        assert!(!out_b.success(), "tree b must be terminated");
        assert!(
            began.elapsed() < Duration::from_secs(5),
            "shutdown took too long: {:?}",
            began.elapsed()
        );
        std::thread::sleep(Duration::from_millis(1200));
        assert!(!marker_a.exists(), "tree a's grandchild must be dead");
        assert!(!marker_b.exists(), "tree b's grandchild must be dead");
        assert_eq!(
            active_count(),
            0,
            "all registrations removed after shutdown"
        );
    }
}
