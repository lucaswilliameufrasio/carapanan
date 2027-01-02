//! The files a card left as evidence. Agents wrote them, so a browser only ever shows pictures,
//! videos and plain text, and a link never leads out of the card's folder.

use crate::shown;
use axum::{
    body::Body,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    fs,
    ops::RangeInclusive,
    path::{Component, Path, PathBuf},
};

const MAX_FILES: usize = 400;
const MAX_TEXT_BYTES: u64 = 2 * 1024 * 1024;
const MAX_MEDIA_BYTES: u64 = 128 * 1024 * 1024;

fn kind(path: &Path) -> Option<(&'static str, &'static str)> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "png" => ("image", "image/png"),
        "jpg" | "jpeg" => ("image", "image/jpeg"),
        "webp" => ("image", "image/webp"),
        "webm" => ("video", "video/webm"),
        "mp4" => ("video", "video/mp4"),
        "txt" | "log" | "md" | "json" | "diff" => ("text", "text/plain; charset=utf-8"),
        _ => return None,
    })
}

/// The files of the last attempt and the ones of the whole card, without following links.
pub(crate) fn list(folder: &Path, attempt: u32) -> Vec<Value> {
    let mut files = Vec::new();
    for (group, place) in [
        ("artifact", format!("attempt-{attempt}/artifacts")),
        ("attempt", format!("attempt-{attempt}")),
    ] {
        let mut names: Vec<PathBuf> = fs::read_dir(folder.join(&place))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .map(|entry| PathBuf::from(entry.file_name()))
            .filter(|name| name.to_str().is_some_and(|name| !name.starts_with('.')))
            .collect();
        names.sort();
        for name in names {
            if let Some((kind, _)) = kind(&name)
                && files.len() < MAX_FILES
            {
                files.push(json!({
                    "group": group,
                    "kind": kind,
                    "name": shown::clean(&name.to_string_lossy()),
                    "path": format!("{place}/{}", name.to_string_lossy()),
                }));
            }
        }
    }
    files
}

/// Where a file is, when it is a plain file inside the folder.
fn find(folder: &Path, wanted: &str) -> Option<PathBuf> {
    let wanted = Path::new(wanted);
    let mut path = folder.to_owned();
    for part in wanted.components() {
        let Component::Normal(name) = part else {
            return None;
        };
        if name.to_str()?.starts_with('.') {
            return None;
        }
        path.push(name);
        if fs::symlink_metadata(&path).ok()?.is_symlink() {
            return None;
        }
    }
    path.is_file().then_some(path)
}

pub(crate) fn file(folder: &Path, wanted: &str, headers: &HeaderMap) -> Response {
    let missing = || StatusCode::NOT_FOUND.into_response();
    let Some(path) = find(folder, wanted) else {
        return missing();
    };
    let Some((kind, mime)) = kind(&path) else {
        return missing();
    };
    let limit = if kind == "text" {
        MAX_TEXT_BYTES
    } else {
        MAX_MEDIA_BYTES
    };
    if fs::metadata(&path).map_or(u64::MAX, |file| file.len()) > limit {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }
    let Ok(bytes) = fs::read(&path) else {
        return missing();
    };
    if kind == "text" {
        let text = shown::clean(&String::from_utf8_lossy(&bytes));
        return ([(header::CONTENT_TYPE, mime)], text).into_response();
    }
    let total = bytes.len();
    let common = [
        (header::CONTENT_TYPE, mime),
        (header::ACCEPT_RANGES, "bytes"),
    ];
    // Players ask for pieces of a video, and some refuse to play without them.
    match headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| range(value, total))
    {
        Some(piece) => (
            StatusCode::PARTIAL_CONTENT,
            common,
            [(
                header::CONTENT_RANGE,
                format!("bytes {}-{}/{total}", piece.start(), piece.end()),
            )],
            Body::from(bytes[piece].to_vec()),
        )
            .into_response(),
        None => (common, Body::from(bytes)).into_response(),
    }
}

/// One piece, as `bytes=10-20` or `bytes=10-`. Anything else gets the whole file.
fn range(value: &str, total: usize) -> Option<RangeInclusive<usize>> {
    let (start, end) = value.strip_prefix("bytes=")?.split_once('-')?;
    let start: usize = start.parse().ok()?;
    let last = total.checked_sub(1)?;
    let end = if end.is_empty() {
        last
    } else {
        end.parse::<usize>().ok()?.min(last)
    };
    (start <= end).then_some(start..=end)
}

#[cfg(test)]
mod tests {
    use super::range;

    #[test]
    fn a_range_never_leaves_the_file() {
        assert_eq!(range("bytes=0-", 10), Some(0..=9));
        assert_eq!(range("bytes=2-99", 10), Some(2..=9));
        for wrong in [
            "bytes=10-",
            "bytes=5-2",
            "bytes=-3",
            "itens=0-1",
            "bytes=0-",
        ] {
            let total = if wrong == "bytes=0-" { 0 } else { 10 };
            assert_eq!(range(wrong, total), None, "{wrong}");
        }
    }
}
