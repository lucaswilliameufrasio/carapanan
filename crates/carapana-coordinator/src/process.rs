use crate::CoordinatorError;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

const MAX_OUTPUT_BYTES: u64 = 32 * 1024 * 1024;
const POLL: Duration = Duration::from_millis(50);
/// Time to leave alone after a polite request, so an agent saves its session and cleans up.
const GRACE: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ending {
    Exited(i32),
    TimedOut,
    OutputTooLarge,
    Interrupted,
}

impl Ending {
    pub(crate) fn succeeded(self) -> bool {
        self == Self::Exited(0)
    }

    pub(crate) fn describe(self) -> String {
        match self {
            Self::Exited(code) => format!("exit {code}"),
            Self::TimedOut => "timed out".into(),
            Self::OutputTooLarge => "stopped: too much output".into(),
            Self::Interrupted => "interrupted by the operator".into(),
        }
    }
}

/// Run in its own process group with file-backed output, and leave no descendant behind.
pub(crate) fn run(
    command: &mut Command,
    input: Option<&Path>,
    stdout: &Path,
    stderr: &Path,
    timeout: Duration,
    stop: &AtomicBool,
) -> Result<Ending, CoordinatorError> {
    let stdin = match input {
        Some(path) => Stdio::from(File::open(path)?),
        None => Stdio::null(),
    };
    let mut child = command
        .stdin(stdin)
        .stdout(File::create(stdout)?)
        .stderr(File::create(stderr)?)
        .process_group(0)
        .spawn()
        .map_err(|error| {
            CoordinatorError::refused(format!(
                "could not start {}: {error}",
                command.get_program().to_string_lossy()
            ))
        })?;
    let group = rustix::process::Pid::from_child(&child);
    let started = Instant::now();
    let ending = loop {
        if let Some(status) = child.try_wait()? {
            break Ending::Exited(status.code().unwrap_or(-1));
        }
        if stop.load(Ordering::Acquire) {
            break Ending::Interrupted;
        }
        if started.elapsed() > timeout {
            break Ending::TimedOut;
        }
        if std::fs::metadata(stdout)?.len() + std::fs::metadata(stderr)?.len() > MAX_OUTPUT_BYTES {
            break Ending::OutputTooLarge;
        }
        thread::sleep(POLL);
    };
    if !matches!(ending, Ending::Exited(_)) {
        let _ = rustix::process::kill_process(group, rustix::process::Signal::TERM);
        let asked = Instant::now();
        while child.try_wait()?.is_none() && asked.elapsed() < GRACE {
            thread::sleep(POLL);
        }
    }
    // The group can outlive its leader; a missing group is the expected case.
    let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    child.wait()?;
    Ok(ending)
}

/// The end of a log, where failures usually are.
pub(crate) fn tail(path: &Path, limit: u64) -> Result<String, CoordinatorError> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(limit)))?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// A shell command that sees the system read-only, an empty home and a writable worktree.
/// The code under test was written by an agent, so it never runs with the operator's access.
pub(crate) fn isolated(
    script: &str,
    worktree: &Path,
    repository_git: &Path,
    readable: &[PathBuf],
    artifacts: &Path,
    network: bool,
) -> Result<Command, CoordinatorError> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| CoordinatorError::refused("HOME is not set"))?;
    let mut command = Command::new("bwrap");
    command.args([
        "--die-with-parent",
        "--new-session",
        "--unshare-pid",
        "--unshare-ipc",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--tmpfs",
        "/tmp",
        "--tmpfs",
        "/var/tmp",
        "--tmpfs",
        "/run",
    ]);
    if network {
        // Name resolution on systemd hosts goes through a file under /run.
        command.args([
            "--ro-bind-try",
            "/run/systemd/resolve",
            "/run/systemd/resolve",
        ]);
    } else {
        command.arg("--unshare-net");
    }
    command.arg("--tmpfs").arg(&home);
    for relative in [
        ".cargo/bin",
        ".cargo/registry",
        ".cargo/git",
        ".rustup",
        ".local/share/mise",
        ".cache/ms-playwright",
    ] {
        let path = home.join(relative);
        command.arg("--ro-bind-try").arg(&path).arg(&path);
    }
    for path in readable {
        command.arg("--ro-bind").arg(path).arg(path);
    }
    command
        .arg("--ro-bind")
        .arg(repository_git)
        .arg(repository_git)
        .arg("--bind")
        .arg(worktree)
        .arg(worktree)
        .arg("--bind")
        .arg(artifacts)
        .arg(artifacts)
        .arg("--chdir")
        .arg(worktree)
        .arg("--clearenv")
        .arg("--setenv")
        .arg("HOME")
        .arg(&home)
        // A check can leave videos, screenshots or measurements here.
        .arg("--setenv")
        .arg("CARAPANA_EVIDENCE")
        .arg(artifacts)
        .arg("--setenv")
        .arg("PATH")
        .arg(std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into()))
        .args(["--setenv", "LANG", "C.UTF-8", "--setenv", "CI", "true"])
        .args(["--", "sh", "-c", script]);
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_that_takes_too_long_may_clean_up_before_it_ends() {
        let directory = std::env::temp_dir().join(format!("carapana-end-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let (stdout, stderr) = (directory.join("out"), directory.join("err"));
        let ending = run(
            Command::new("sh").args([
                "-c",
                "trap 'echo cleaned; exit 0' TERM; echo started; while :; do sleep 0.05; done",
            ]),
            None,
            &stdout,
            &stderr,
            Duration::from_millis(500),
            &AtomicBool::new(false),
        )
        .unwrap();
        let output = std::fs::read_to_string(&stdout).unwrap();
        std::fs::remove_dir_all(&directory).unwrap();
        assert_eq!(ending, Ending::TimedOut);
        assert_eq!(output, "started\ncleaned\n");
    }
}
