//! The built web application, read from disk.

use axum::{
    body::Body,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use std::path::{Component, Path};

/// A file of the application. Any other address is a screen, and the application draws it.
pub(crate) async fn file(assets: &Path, address: &str) -> Response {
    let wanted = Path::new(address.trim_start_matches('/'));
    // Only plain names: no `..`, no root, nothing that leaves the folder.
    let plain = wanted
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    let hidden = address.split('/').any(|part| part.starts_with('.'));
    if !plain || hidden || address.contains(['%', '\\']) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if wanted.extension().is_some() {
        return match tokio::fs::read(assets.join(wanted)).await {
            Ok(bytes) => answer(bytes, kind(wanted), address.contains("/immutable/")),
            Err(_) => StatusCode::NOT_FOUND.into_response(),
        };
    }
    match tokio::fs::read(assets.join("index.html")).await {
        Ok(bytes) => answer(bytes, "text/html; charset=utf-8", false),
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            "The web application is not installed here.\n",
        )
            .into_response(),
    }
}

fn answer(bytes: Vec<u8>, kind: &'static str, immutable: bool) -> Response {
    let cache = if immutable {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    (
        [(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, cache)],
        Body::from(bytes),
    )
        .into_response()
}

fn kind(path: &Path) -> &'static str {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "webmanifest") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}
