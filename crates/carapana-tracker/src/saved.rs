//! The sign-in, in a file only the operator can read.

use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

const FILE: &str = "tracker.json";

/// It has no `Debug`, so its secrets never reach a log by accident.
#[derive(Deserialize, Serialize)]
pub(crate) struct Saved {
    pub(crate) name: String,
    pub(crate) url: String,
    pub(crate) token_endpoint: String,
    pub(crate) client_id: String,
    pub(crate) client_secret: String,
    pub(crate) access_token: String,
    pub(crate) refresh_token: Option<String>,
    pub(crate) expires_at_ms: i64,
}

/// Held until dropped. Other processes wait.
pub(crate) fn folder_lock(data: &Path) -> io::Result<File> {
    let file = private().open(data.join("tracker.lock"))?;
    file.lock()?;
    Ok(file)
}

pub(crate) fn load(data: &Path) -> io::Result<Option<Saved>> {
    match fs::read(data.join(FILE)) {
        Ok(content) => Ok(Some(serde_json::from_slice(&content)?)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn save(data: &Path, saved: &Saved) -> io::Result<()> {
    let partial = data.join("tracker.partial");
    // One left by a crash could have other permissions.
    match fs::remove_file(&partial) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = private().create_new(true).open(&partial)?;
    file.write_all(&serde_json::to_vec(saved)?)?;
    file.sync_all()?;
    fs::rename(partial, data.join(FILE))
}

pub(crate) fn remove(data: &Path) -> io::Result<bool> {
    match fs::remove_file(data.join(FILE)) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn private() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.create(true).append(true).mode(0o600);
    options
}
