use crate::CoordinatorError;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

/// Run Git without hooks. The worktree is writable by the agent, and a repository can point its
/// hooks there, so running them would execute agent code with the operator's access.
pub(crate) fn git(directory: &Path, arguments: &[&str]) -> Result<String, CoordinatorError> {
    let output = Command::new("git")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
        ])
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()?;
    if !output.status.success() {
        return Err(CoordinatorError::refused(format!(
            "git {} failed: {}",
            arguments.first().unwrap_or(&""),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned())
}

pub(crate) fn common_directory(repository: &Path) -> Result<PathBuf, CoordinatorError> {
    let path = git(
        repository,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    Ok(PathBuf::from(path))
}

/// Push with the operator's hooks, unless those hooks live where the agent can write.
pub(crate) fn push(worktree: &Path, branch: &str) -> Result<(), CoordinatorError> {
    let hooks = PathBuf::from(git_path(worktree, "hooks")?);
    let hooks = hooks.canonicalize().unwrap_or(hooks);
    if hooks.starts_with(worktree.canonicalize()?) {
        return Err(CoordinatorError::refused(
            "this repository keeps its Git hooks inside the worktree; push it yourself after review",
        ));
    }
    let output = Command::new("git")
        .arg("-C")
        .arg(worktree)
        .args(["push", "--set-upstream", "origin", branch])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()?;
    if !output.status.success() {
        return Err(CoordinatorError::refused(format!(
            "push failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

fn git_path(worktree: &Path, name: &str) -> Result<String, CoordinatorError> {
    // This lookup needs the real hooks path, so it does not go through `git`.
    let output = Command::new("git")
        .arg("-C")
        .arg(worktree)
        .args(["rev-parse", "--path-format=absolute", "--git-path", name])
        .output()?;
    if !output.status.success() {
        return Err(CoordinatorError::refused("could not locate the Git hooks"));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned())
}
