use std::{path::PathBuf, time::Duration};

use axum::{
    body::Body,
    extract::Request,
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use tokio::time::timeout;

const WEB_ROOT: &str = "/usr/local/share/mint/web";
const MAX_ASSET_BYTES: usize = 8 * 1024 * 1024;
const MAX_WASM_BYTES: usize = 32 * 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(3);

fn asset_path(uri_path: &str) -> Option<(PathBuf, &'static str)> {
    let path = uri_path.strip_prefix('/')?;
    if path == "manifest.webmanifest" {
        return Some((PathBuf::from(path), "application/manifest+json"));
    }
    if path == "sw.js" {
        return Some((PathBuf::from(path), "text/javascript; charset=utf-8"));
    }
    let relative = path.strip_prefix("assets/")?;
    if relative.is_empty()
        || relative.contains('/')
        || relative.len() > 255
        || relative.split('/').any(|part| {
            part.is_empty()
                || part == "."
                || part == ".."
                || !part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        })
    {
        return None;
    }
    let content_type = match relative.rsplit('.').next()? {
        "mjs" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        _ => return None,
    };
    Some((PathBuf::from(path), content_type))
}

fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(header::CACHE_CONTROL, "no-store")],
        "Not found",
    )
        .into_response()
}

pub(super) async fn fallback(request: Request) -> Response {
    if request.method() != axum::http::Method::GET && request.method() != axum::http::Method::HEAD {
        return not_found();
    }
    let path = request.uri().path();
    if path.starts_with("/api/") || matches!(path, "/ws" | "/healthz" | "/readyz") {
        return not_found();
    }

    let web_root = std::env::var_os("MINT_WEB_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(WEB_ROOT));
    let (file, content_type, cache_control) = match asset_path(path) {
        Some((relative, content_type)) => (
            web_root.join(relative),
            content_type,
            if path.starts_with("/assets/app-") {
                "public, max-age=31536000, immutable"
            } else {
                "public, max-age=3600"
            },
        ),
        None => (
            web_root.join("index.html"),
            "text/html; charset=utf-8",
            "no-cache",
        ),
    };

    let bytes = match timeout(READ_TIMEOUT, tokio::fs::read(file)).await {
        Ok(Ok(bytes))
            if bytes.len()
                <= if content_type == "application/wasm" {
                    MAX_WASM_BYTES
                } else {
                    MAX_ASSET_BYTES
                } =>
        {
            bytes
        }
        _ => return not_found(),
    };
    let mut response = Response::new(if request.method() == axum::http::Method::HEAD {
        Body::empty()
    } else {
        Body::from(bytes.clone())
    });
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Ok(value) = HeaderValue::from_str(&bytes.len().to_string()) {
        headers.insert(header::CONTENT_LENGTH, value);
    }
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    if path.starts_with("/assets/") {
        // Pages of plugins have no origin, and letters are only read across origins when that is allowed.
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'; frame-src 'self'; object-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: https://lh3.googleusercontent.com https://yt3.ggpht.com https://yt3.googleusercontent.com https://i.ytimg.com https://*.musixmatch.com; media-src 'self' blob: data:; connect-src 'self' ws: wss: https://huggingface.co https://*.huggingface.co https://*.hf.co; worker-src 'self' blob:",
        ),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_routes_are_confined_and_have_explicit_types() {
        assert_eq!(
            asset_path("/assets/app-ab12.js"),
            Some((
                PathBuf::from("assets/app-ab12.js"),
                "text/javascript; charset=utf-8"
            ))
        );
        assert_eq!(
            asset_path("/assets/ort-wasm-simd-threaded.wasm"),
            Some((
                PathBuf::from("assets/ort-wasm-simd-threaded.wasm"),
                "application/wasm"
            ))
        );
        for path in [
            "/assets/../secret",
            "/assets/%2e%2e/secret",
            "/assets/a/b.js",
            "/assets/",
            "/assets/file.exe",
            "/other/file.js",
        ] {
            assert_eq!(asset_path(path), None, "{path}");
        }
    }
}
