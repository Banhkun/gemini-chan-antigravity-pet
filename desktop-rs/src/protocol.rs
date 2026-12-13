use http::{header, Request, Response, StatusCode};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

pub type SkinRouteMap = Arc<RwLock<HashMap<String, PathBuf>>>;

fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs" | "cjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("webm") => "video/webm",
        Some("gif") => "image/gif",
        Some("wav") => "audio/wav",
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("ico") => "image/x-icon",
        _ => "application/octet-stream",
    }
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn sanitize_rel_path(raw: &str) -> Option<PathBuf> {
    let decoded = percent_decode(raw);
    let trimmed = decoded.trim_start_matches('/');
    let mut out = PathBuf::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}

fn serve_file(path: &Path, range_header: Option<&str>) -> Response<Vec<u8>> {
    let mime = mime_for_path(path);
    let Ok(meta) = fs::metadata(path) else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Vec::new())
            .unwrap();
    };
    if !meta.is_file() {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Vec::new())
            .unwrap();
    }
    let total = meta.len();

    if let Some(range) = range_header.and_then(|r| r.strip_prefix("bytes=")) {
        if let Some((start_s, end_s)) = range.split_once('-') {
            let start = start_s.trim().parse::<u64>().unwrap_or(0);
            let end = if end_s.trim().is_empty() {
                total.saturating_sub(1)
            } else {
                end_s
                    .trim()
                    .parse::<u64>()
                    .unwrap_or(total.saturating_sub(1))
                    .min(total.saturating_sub(1))
            };
            if start <= end && start < total {
                let len = (end - start + 1) as usize;
                let mut buf = vec![0u8; len];
                if let Ok(mut file) = File::open(path) {
                    if file.seek(SeekFrom::Start(start)).is_ok() && file.read_exact(&mut buf).is_ok()
                    {
                        return Response::builder()
                            .status(StatusCode::PARTIAL_CONTENT)
                            .header(header::CONTENT_TYPE, mime)
                            .header(header::ACCEPT_RANGES, "bytes")
                            .header(
                                header::CONTENT_RANGE,
                                format!("bytes {start}-{end}/{total}"),
                            )
                            .header(header::CONTENT_LENGTH, len.to_string())
                            .header(header::CACHE_CONTROL, "no-store")
                            .body(buf)
                            .unwrap();
                    }
                }
            }
        }
    }

    match fs::read(path) {
        Ok(bytes) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, mime)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, bytes.len().to_string())
            .header(header::CACHE_CONTROL, "no-store")
            .body(bytes)
            .unwrap(),
        Err(_) => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Vec::new())
            .unwrap(),
    }
}

pub fn handle_petapp_request(
    repo_root: &Path,
    skin_routes: &SkinRouteMap,
    request: Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    let uri_path = request.uri().path();
    if uri_path == "/desktop/multi-pet.css" {
        let css = include_bytes!("multi_pet.css").to_vec();
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/css; charset=utf-8")
            .header(header::CONTENT_LENGTH, css.len().to_string())
            .header(header::CACHE_CONTROL, "no-store")
            .body(css)
            .unwrap();
    }
    let range = request
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());

    if let Some(skin_key) = uri_path.strip_prefix("/gemini-skin/") {
        if let Ok(map) = skin_routes.read() {
            if let Some(file_path) = map.get(skin_key) {
                return serve_file(file_path, range);
            }
        }
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Vec::new())
            .unwrap();
    }

    let Some(rel) = sanitize_rel_path(uri_path) else {
        return Response::builder()
            .status(StatusCode::FORBIDDEN)
            .body(Vec::new())
            .unwrap();
    };
    let full = repo_root.join(rel);
    serve_file(&full, range)
}
