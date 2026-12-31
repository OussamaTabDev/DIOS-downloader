use super::Shared;
use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use maud::Markup;

const CSS: &str = include_str!("../../assets/web/app.css");
const JS: &str = include_str!("../../assets/web/app.js");
const WIN_JS: &str = include_str!("../../assets/web/win.js");
const HTMX_JS: &str = include_str!("../../assets/web/htmx.min.js");
const SSE_JS: &str = include_str!("../../assets/web/htmx-sse.js");
const MORPH_JS: &str = include_str!("../../assets/web/idiomorph-ext.min.js");
const LOGO_SVG: &[u8] = include_bytes!("../../assets/img/logo.svg");
const LOGO_DARK: &[u8] = include_bytes!("../../assets/img/logo-dark.svg");
const FONT_OUTFIT: &[u8] = include_bytes!("../../assets/web/outfit-700.woff2");

pub(super) async fn index(State(app): State<Shared>) -> Markup {
    super::page::document(&app)
}

pub(super) async fn static_file(axum::extract::Path(name): axum::extract::Path<String>) -> Response {
    let (ct, body): (&str, Body) = match name.as_str() {
        "app.css" => ("text/css; charset=utf-8", Body::from(CSS)),
        "app.js" => ("text/javascript; charset=utf-8", Body::from(JS)),
        "win.js" => ("text/javascript; charset=utf-8", Body::from(WIN_JS)),
        "htmx.min.js" => ("text/javascript; charset=utf-8", Body::from(HTMX_JS)),
        "htmx-sse.js" => ("text/javascript; charset=utf-8", Body::from(SSE_JS)),
        "idiomorph-ext.min.js" => ("text/javascript; charset=utf-8", Body::from(MORPH_JS)),
        "logo.svg" => ("image/svg+xml", Body::from(LOGO_SVG)),
        "logo-dark.svg" => ("image/svg+xml", Body::from(LOGO_DARK)),
        "outfit-700.woff2" => ("font/woff2", Body::from(FONT_OUTFIT)),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let mut r = Response::new(body);
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    // the files are part of the program; a restart is the only time they change
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("max-age=3600"));
    r
}

/// The picture behind the window (Options > Appearance) – only that one file.
pub(super) async fn background(State(app): State<Shared>) -> Response {
    let path = app.mgr.peek(|s| s.background_image.clone());
    if path.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let p = std::path::PathBuf::from(&path);
    let ct = match batiie_engine::filename::extension(&path).as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    match tokio::fs::read(&p).await {
        Ok(b) if b.len() < 40_000_000 => {
            let mut r = Response::new(Body::from(b));
            r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
            r
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}
